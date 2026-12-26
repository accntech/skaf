//! The book and journal layouts used when formatting reference entries.

#[derive(Clone, Copy, Debug)]
pub(crate) enum Field {
    Number,
    Names,
    Title,
    Year,
    Publisher,
    City,
    Imprint,
    Journal,
    Volume,
    Pages,
    Url,
    PublicationType,
    EndOfSentence,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Placement {
    pub(crate) field: Field,
    pub(crate) omit_if_empty: bool,
    pub(crate) prefix: &'static str,
    pub(crate) suffix: &'static str,
}

#[derive(Debug)]
pub(super) struct Layout {
    pub(super) fields: &'static [Placement],
    pub(super) description: &'static str,
}

// Use one declaration for the field order and the public description. The
// writer reads the typed placements directly and never parses the description.
macro_rules! layout {
    ($($mode:ident $field:ident($prefix:literal, $suffix:literal)),+ $(,)?) => {
        Layout {
            fields: &[$(Placement {
                field: Field::$field,
                omit_if_empty: layout!(@optional $mode),
                prefix: $prefix,
                suffix: $suffix,
            }),+],
            description: concat!($(layout!(@describe $mode $field $prefix $suffix)),+),
        }
    };
    (@optional include) => { false };
    (@optional present) => { true };
    (@describe include EndOfSentence $prefix:literal $suffix:literal) => { "." };
    (@describe include $field:ident $prefix:literal $suffix:literal) => {
        concat!($prefix, "${", stringify!($field), "}", $suffix)
    };
    (@describe present $field:ident $prefix:literal $suffix:literal) => {
        concat!("?[", $prefix, "${", stringify!($field), "}", $suffix, "]")
    };
}

pub(super) const APA: [Layout; 2] = [
    layout!(
        present Names("", ". "),
        include Year("(", "). "),
        include Title("", "."),
        present Publisher(" ", "."),
        present Url(" ", ""),
    ),
    layout!(
        present Names("", ". "),
        include Year("(", "). "),
        include Title("", ". "),
        include Journal("", ""),
        present Volume(", ", ""),
        present Pages(", ", ""),
        include EndOfSentence("", ""),
        present Url(" ", ""),
    ),
];

pub(super) const CHICAGO: [Layout; 2] = [
    layout!(
        present Names("", ". "),
        include Year("", ". "),
        include Title("", "."),
        present Imprint(" ", "."),
        present Url(" ", ""),
    ),
    layout!(
        present Names("", ". "),
        include Year("", ". "),
        include Title("", ". "),
        include Journal("", ""),
        present Volume(", ", ""),
        present Pages(", ", ""),
        include EndOfSentence("", ""),
        present Url(" ", ""),
    ),
];

pub(super) const GB: [Layout; 2] = [
    layout!(
        include Number("[", "] "),
        present Names("", ". "),
        include Title("", ""),
        include PublicationType("[", "]."),
        present Imprint(" ", ","),
        include Year(" ", "."),
        present Url(" ", "."),
    ),
    layout!(
        include Number("[", "] "),
        present Names("", ". "),
        include Title("", ""),
        include PublicationType("[", "]. "),
        include Journal("", ", "),
        include Year("", ""),
        present Volume(", ", ""),
        present Pages(": ", ""),
        include EndOfSentence("", ""),
        present Url(" ", "."),
    ),
];

pub(super) const GOST: [Layout; 2] = [
    layout!(
        include Number("", ". "),
        present Names("", " "),
        include Title("", ". –"),
        present City(" ", " :"),
        present Publisher(" ", ","),
        include Year(" ", "."),
        present Url(" – URL: ", "."),
    ),
    layout!(
        include Number("", ". "),
        present Names("", " "),
        include Title("", " // "),
        include Journal("", ". – "),
        include Year("", "."),
        present Volume(" – Vol. ", "."),
        present Pages(" – P. ", "."),
        present Url(" – URL: ", "."),
    ),
];

pub(super) const HARVARD: [Layout; 2] = [
    layout!(
        present Names("", ", "),
        include Year("", ". "),
        include Title("", "."),
        present Imprint(" ", "."),
        present Url(" Available at: <", ">."),
    ),
    layout!(
        present Names("", ", "),
        include Year("", ". "),
        include Title("", ". "),
        include Journal("", ""),
        present Volume(", ", ""),
        present Pages(", pp. ", ""),
        include EndOfSentence("", ""),
        present Url(" Available at: <", ">."),
    ),
];

pub(super) const IEEE: [Layout; 2] = [
    layout!(
        include Number("[", "] "),
        present Names("", ", "),
        include Title("“", ",”"),
        present Imprint(" ", ","),
        include Year(" ", "."),
        present Url(" ", ""),
    ),
    layout!(
        include Number("[", "] "),
        present Names("", ", "),
        include Title("“", ",” "),
        include Journal("", ""),
        present Volume(", ", ""),
        present Pages(", ", ""),
        include Year(", ", "."),
        present Url(" ", ""),
    ),
];

pub(super) const ISO_DATE: [Layout; 2] = [
    layout!(
        present Names("", ", "),
        include Year("", ". "),
        include Title("", "."),
        present Imprint(" ", "."),
        present Url(" Available from: ", ""),
    ),
    layout!(
        present Names("", ", "),
        include Year("", ". "),
        include Title("", ". "),
        include Journal("", ""),
        present Volume(", ", ""),
        present Pages(", ", ""),
        include EndOfSentence("", ""),
        present Url(" Available from: ", ""),
    ),
];

pub(super) const ISO_NUMBER: [Layout; 2] = [
    layout!(
        include Number("", ". "),
        present Names("", ". "),
        include Title("", "."),
        present Imprint(" ", ","),
        include Year(" ", "."),
        present Url(" Available from: ", ""),
    ),
    layout!(
        include Number("", ". "),
        present Names("", ". "),
        include Title("", ". "),
        include Journal("", ". "),
        include Year("", ""),
        present Volume(", ", ""),
        present Pages(", ", ""),
        include EndOfSentence("", ""),
        present Url(" Available from: ", ""),
    ),
];

pub(super) const MLA: [Layout; 2] = [
    layout!(
        present Names("", ". "),
        include Title("“", ".”"),
        present Publisher(" ", ","),
        include Year(" ", "."),
        present Url(" ", ""),
    ),
    layout!(
        present Names("", ". "),
        include Title("“", ".” "),
        include Journal("", ""),
        present Volume(", ", ""),
        present Pages(", ", ""),
        include Year(", ", "."),
        present Url(" ", ""),
    ),
];

pub(super) const SIST: [Layout; 2] = [
    layout!(
        include Number("", ") "),
        present Names("", ". "),
        include Title("", "."),
        present City(" ", ","),
        present Publisher(" ", ","),
        include Year(" ", "."),
        present Url(" ", ""),
    ),
    layout!(
        include Number("", ") "),
        present Names("", ". "),
        include Title("", ". "),
        include Journal("", ". "),
        include Year("", ""),
        present Volume(", vol. ", ""),
        present Pages(", p. ", ""),
        include EndOfSentence("", ""),
        present Url(" ", ""),
    ),
];

pub(super) const TURABIAN: [Layout; 2] = [
    layout!(
        present Names("", ". "),
        include Title("", "."),
        present Imprint(" ", ","),
        include Year(" ", "."),
        present Url(" ", ""),
    ),
    layout!(
        present Names("", ". "),
        include Title("“", ".” "),
        include Journal("", ""),
        present Volume(" ", ""),
        include Year(" (", ")"),
        present Pages(": ", ""),
        include EndOfSentence("", ""),
        present Url(" ", ""),
    ),
];
