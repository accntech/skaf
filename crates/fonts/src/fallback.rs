//! Resolve a PDF font request without hiding substitution from the UI.
use crate::{EmbeddedFace, Std14, Std14Match};
#[derive(Clone, Copy, Debug, Default)]
pub struct Request<'a> {
    pub base_font: &'a str,
    pub embedded: bool,
    pub flags: u32,
    pub ordering: Option<&'a str>,
}
#[derive(Clone, Copy)]
pub enum Face {
    Embedded,
    Standard14(Std14),
    Craft(&'static EmbeddedFace),
    None,
}
impl std::fmt::Debug for Face {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Embedded => out.write_str("Embedded"),
            Self::None => out.write_str("None"),
            Self::Standard14(f) => out.debug_tuple("Standard14").field(&f.base_font()).finish(),
            Self::Craft(f) => out.debug_tuple("Craft").field(&f.name()).finish(),
        }
    }
}
impl PartialEq for Face {
    fn eq(&self, other: &Self) -> bool {
        match *self {
            Self::None => matches!(other, Self::None),
            Self::Embedded => matches!(other, Self::Embedded),
            Self::Standard14(f) => matches!(*other,Self::Standard14(g) if f==g),
            Self::Craft(f) => matches!(*other,Self::Craft(g) if std::ptr::eq(f,g)),
        }
    }
}
impl Eq for Face {}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Embedded,
    NamedStandard14,
    NameHintedStandard14,
    ExactCraftFamily,
    ScriptFace,
    NoFaceForScript,
    StyleMatched,
}
impl Why {
    pub fn note(self) -> &'static str {
        match self {
            Self::Embedded => "Baya PDF uses the font embedded in this document.",
            Self::NamedStandard14 => "The name matches one of the standard 14 PDF fonts or an alias.",
            Self::NameHintedStandard14 => "The family name hints at one of the standard PDF fonts.",
            Self::ExactCraftFamily => "Baya PDF has the requested font family.",
            Self::ScriptFace => "The substitute supports the script declared in the PDF.",
            Self::NoFaceForScript => "Baya PDF has no licensed face for this script and leaves a gap rather than the wrong glyphs.",
            Self::StyleMatched => "Baya PDF matched the family, weight and slant using the font descriptor flags.",
        }
    }
    pub fn is_faithful(self) -> bool {
        self == Self::Embedded
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Substitution {
    pub face: Face,
    pub why: Why,
}
impl Substitution {
    pub fn face_name(&self) -> Option<String> {
        match self.face {
            Face::Craft(f) => Some(f.name()),
            Face::Standard14(s) => Some(s.base_font().into()),
            _ => None,
        }
    }
}
fn from_descriptor(flags: u32) -> Std14 {
    use Std14::*;
    let family = if flags & 1 != 0 {
        [Courier, CourierOblique, CourierBold, CourierBoldOblique]
    } else if flags & 2 != 0 {
        [TimesRoman, TimesItalic, TimesBold, TimesBoldItalic]
    } else {
        [Helvetica, HelveticaOblique, HelveticaBold, HelveticaBoldOblique]
    };
    family[usize::from(flags & 64 != 0) + 2 * usize::from(flags & (1 << 18) != 0)]
}
pub fn substitute(req: &Request<'_>) -> Substitution {
    let (face, why) = if req.embedded {
        (Face::Embedded, Why::Embedded)
    } else if let Some((face, method)) = Std14::recognise(req.base_font) {
        (
            Face::Standard14(face),
            match method {
                Std14Match::Alias => Why::NamedStandard14,
                Std14Match::FamilyHint => Why::NameHintedStandard14,
            },
        )
    } else if let Some(face) = crate::embedding::matching_faces(req.base_font).into_iter().next() {
        (Face::Craft(face), Why::ExactCraftFamily)
    } else {
        match req.ordering {
            Some("Japan1") => crate::CRAFT_FONTS
                .iter()
                .find(|f| f.has_script("Jpan"))
                .map_or((Face::None, Why::NoFaceForScript), |f| (Face::Craft(f), Why::ScriptFace)),
            Some("GB1" | "CNS1" | "Korea1" | "KR") => (Face::None, Why::NoFaceForScript),
            _ => (Face::Standard14(from_descriptor(req.flags)), Why::StyleMatched),
        }
    };
    Substitution { face, why }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req<'a>(base: &'a str, embedded: bool, flags: u32, ordering: Option<&'a str>) -> Request<'a> {
        Request { base_font: base, embedded, flags, ordering }
    }

    #[test]
    fn an_embedded_font_is_never_substituted() {
        // True even when the name and flags would otherwise pick something: embedding wins first.
        for (base, ordering) in [("Helvetica", None), ("Whatever", Some("GB1")), ("", None)] {
            let s = substitute(&req(base, true, 0, ordering));
            assert_eq!(s, Substitution { face: Face::Embedded, why: Why::Embedded });
            assert!(s.why.is_faithful());
            assert_eq!(s.face_name(), None, "nothing stands in, so there is no substitute to name");
        }
    }

    #[test]
    fn a_standard_14_name_wins_over_the_flags() {
        // Flags claiming a fixed-pitch serif must not override a name we have exact metrics for.
        let s = substitute(&req("Times-BoldItalic", false, 0b11, None));
        assert_eq!(s.face, Face::Standard14(Std14::TimesBoldItalic));
        assert_eq!(s.why, Why::NamedStandard14);
        assert_eq!(s.face_name().as_deref(), Some("Times-BoldItalic"));
        // Aliases and subset tags resolve the same way.
        for name in ["Arial", "ArialMT", "Arial-Bold", "Symbol", "ZapfDingbats", "CourierNew"] {
            assert_eq!(substitute(&req(name, false, 0, None)).why, Why::NamedStandard14, "{name}");
        }
    }

    #[test]
    fn a_name_hint_is_reported_as_a_guess_not_as_a_standard_14_name() {
        // A house font whose name merely contains "Serif" gets Times, which is a sensible guess --
        // but calling that "names one of the standard 14" would tell the reader something untrue.
        let hinted = substitute(&req("SomeHouseSerif", false, 0, None));
        assert_eq!(hinted.face, Face::Standard14(Std14::TimesRoman));
        assert_eq!(hinted.why, Why::NameHintedStandard14);
        assert!(hinted.why.note().contains("hints at one"), "{}", hinted.why.note());

        // Style words still apply to the guess.
        assert_eq!(substitute(&req("SomeHouseSerif-BoldItalic", false, 0, None)).face, Face::Standard14(Std14::TimesBoldItalic));
        // "Mono" hints at Courier the same way.
        assert_eq!(substitute(&req("HouseMono", false, 0, None)).why, Why::NameHintedStandard14);

        // A real alias is still reported as the request it is.
        for alias in ["Arial", "CourierNew", "Times-Roman", "Symbol"] {
            assert_eq!(substitute(&req(alias, false, 0, None)).why, Why::NamedStandard14, "{alias}");
        }
        // A name with no hint at all falls through to the flags instead.
        assert_eq!(substitute(&req("HouseGrotesk", false, 0b10, None)).why, Why::StyleMatched);
    }

    #[test]
    fn flags_pick_the_nearest_of_the_fourteen() {
        // Bit 1 fixed pitch, bit 2 serif, bit 7 italic, bit 19 ForceBold.
        let cases = [
            (0, Std14::Helvetica),
            (0b10, Std14::TimesRoman),
            (0b1, Std14::Courier),
            (0x40, Std14::HelveticaOblique),
            (0x4_0000, Std14::HelveticaBold),
            (0x4_0040, Std14::HelveticaBoldOblique),
            (0b10 | 0x40, Std14::TimesItalic),
            (0b10 | 0x4_0000, Std14::TimesBold),
            (0b10 | 0x4_0040, Std14::TimesBoldItalic),
            (0b1 | 0x40, Std14::CourierOblique),
            (0b1 | 0x4_0000, Std14::CourierBold),
            (0b1 | 0x4_0040, Std14::CourierBoldOblique),
            // Fixed pitch and serif together: monospace is the stronger signal for layout.
            (0b11, Std14::Courier),
        ];
        for (flags, want) in cases {
            let s = substitute(&req("SomethingUnknown", false, flags, None));
            assert_eq!(s.face, Face::Standard14(want), "flags {flags:#x}");
            assert_eq!(s.why, Why::StyleMatched);
        }
    }

    #[test]
    fn a_script_with_no_licensed_face_reports_none_rather_than_latin() {
        // The user's Chinese PDF draws nothing. The point of this is that we can now say so,
        // instead of quietly standing Helvetica in and showing the wrong glyphs.
        for ordering in ["GB1", "CNS1", "Korea1", "KR"] {
            let s = substitute(&req("SomeCJKFont", false, 0, Some(ordering)));
            assert_eq!(s.face, Face::None, "{ordering}");
            assert_eq!(s.why, Why::NoFaceForScript, "{ordering}");
            assert_eq!(s.face_name(), None);
            assert!(!s.why.is_faithful());
            assert!(s.why.note().contains("no licensed face"), "{ordering}");
        }
    }

    #[test]
    fn identity_ordering_is_not_a_script_and_falls_through_to_the_flags() {
        // /Ordering (Identity) says the codes are glyph ids. It implies nothing about the face,
        // so treating it as a script would invent a substitution the dictionary never asked for.
        let s = substitute(&req("SomeSubsetFont", false, 0b10, Some("Identity")));
        assert_eq!(s.face, Face::Standard14(Std14::TimesRoman));
        assert_eq!(s.why, Why::StyleMatched);
        // An unregistered ordering is treated the same way, not guessed at.
        assert_eq!(substitute(&req("X", false, 0, Some("MadeUp1"))).why, Why::StyleMatched);
    }

    #[test]
    fn japanese_depends_on_craft_fonts_and_says_which_it_got() {
        // craft-fonts is an optional build input, so both outcomes are correct -- but they must be
        // distinguishable, and neither may be a silent Latin stand-in.
        let s = substitute(&req("SomeJapaneseFont", false, 0, Some("Japan1")));
        if crate::CRAFT_FONTS.iter().any(|f| f.has_script("Jpan")) {
            assert_eq!(s.why, Why::ScriptFace);
            assert!(matches!(s.face, Face::Craft(_)));
            assert!(s.face_name().is_some_and(|n| !n.is_empty()));
        } else {
            assert_eq!(s.why, Why::NoFaceForScript);
            assert_eq!(s.face, Face::None);
        }
        assert!(!s.why.is_faithful(), "a substitution is never faithful");
    }

    #[test]
    fn every_why_has_a_distinct_usable_note() {
        let all = [
            Why::Embedded,
            Why::NamedStandard14,
            Why::NameHintedStandard14,
            Why::ExactCraftFamily,
            Why::ScriptFace,
            Why::NoFaceForScript,
            Why::StyleMatched,
        ];
        let mut notes: Vec<&str> = all.iter().map(|w| w.note()).collect();
        notes.sort_unstable();
        let before = notes.len();
        notes.dedup();
        assert_eq!(notes.len(), before, "each reason reads differently");
        assert!(all.iter().all(|w| !w.note().is_empty() && w.note().len() > 20), "notes are sentences, not labels");
        assert_eq!(all.iter().filter(|w| w.is_faithful()).count(), 1, "only an embedded program is faithful");
    }

    #[test]
    fn hostile_input_is_total_and_never_panics() {
        // Every field is attacker-controlled: a name is any bytes the document chose.
        let long = "a".repeat(10_000);
        let names = ["", " ", "+", "ABCDEF+", "\u{0}\u{1}", long.as_str(), "../../etc/passwd", "Ĥéļvéťïçà"];
        for name in names {
            for flags in [0, u32::MAX, 0x4_0040, 1] {
                for ordering in [None, Some(""), Some("Japan1"), Some("\u{0}")] {
                    let s = substitute(&req(name, false, flags, ordering));
                    // Always a decision, and the reason always reads.
                    assert!(!s.why.note().is_empty());
                    assert_eq!(s.face == Face::None, s.why == Why::NoFaceForScript, "only one step declines: {name:?}");
                }
            }
        }
    }
}
