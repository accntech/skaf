//! Font family hints used in the RTF, OpenDocument and Word font tables.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GenericFamily {
    Modern,
    Roman,
    Swiss,
}

fn has(name: &str, fragment: &str) -> bool {
    name.as_bytes().windows(fragment.len()).any(|part| part.eq_ignore_ascii_case(fragment.as_bytes()))
}

pub fn is_mono(name: &str) -> bool {
    name.eq_ignore_ascii_case("Monaco") || ["mono", "code", "Courier", "Menlo", "Consolas"].iter().any(|hint| has(name, hint))
}
impl GenericFamily {
    pub fn of(name: &str) -> Self {
        if is_mono(name) {
            return Self::Modern;
        }
        const ROMAN: &[&str] = &[
            "Roman",
            "serif",
            "Book",
            "Baskerville",
            "Bodoni",
            "Caladea",
            "Cambria",
            "Charter",
            "Constantia",
            "Didot",
            "Garamond",
            "Georgia",
            "Libertine",
            "Minion",
            "Palatino",
            "Times",
        ];
        if !has(name, "sans") && ROMAN.iter().any(|key| has(name, key)) { Self::Roman } else { Self::Swiss }
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::Modern => "modern",
            Self::Swiss => "swiss",
            Self::Roman => "roman",
        }
    }
    pub const fn fixed_pitch(self) -> bool {
        matches!(self, Self::Modern)
    }
}

#[cfg(test)]
mod tests {
    use super::GenericFamily as Family;
    #[test]
    fn generic_pitch_and_case_ignore_ascii_capitalization() {
        for (label, kind) in [
            ("Monaco", Family::Modern),
            ("Noto Sans Serif", Family::Swiss),
            ("Noto Serif", Family::Roman),
            ("ＭＳ ゴシック", Family::Swiss),
            ("Source Code Pro", Family::Modern),
        ] {
            assert_eq!(Family::of(label), kind);
            assert_eq!(Family::of(&label.to_ascii_uppercase()), kind);
            assert_eq!(kind.fixed_pitch(), kind.name() == "modern");
        }
    }
}
