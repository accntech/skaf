//! Localizable validation errors for print settings.

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum PrintError {
    #[error("there are no pages to print")]
    NoPages,
    /// A page number past the end of the document: the number asked for, and the page count.
    #[error("page {0} is out of range (1–{1})")]
    OutOfRange(usize, usize),
    /// A range token that is neither a page number nor a page label.
    #[error("{0:?} is not a page number or label")]
    NotAPage(String),
    /// A range that names more pages than a listing will take, with the limit.
    #[error("the range selects more than {0} pages")]
    TooManySelected(usize),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Spool(String),
    #[error(transparent)]
    Cos(#[from] craft_pdf::cos::CosError),
}

pub type Words<'a> = &'a dyn Fn(&str) -> String;

pub fn in_english(wording: &str) -> String {
    String::from(wording)
}

pub const WORDINGS: &[&str] = &[
    "there are no pages to print",
    "page {n} is out of range (1–{count})",
    "{page} is not a page number or label",
    "the range selects more than {limit} pages",
];

impl PrintError {
    pub fn said(&self, translate: Words) -> String {
        let (template, fields) = match self {
            Self::NoPages => return translate(WORDINGS[0]),
            Self::OutOfRange(requested, count) => (WORDINGS[1], vec![("n", requested.to_string()), ("count", count.to_string())]),
            Self::NotAPage(input) => (WORDINGS[2], vec![("page", format!("{input:?}"))]),
            Self::TooManySelected(limit) => (WORDINGS[3], vec![("limit", limit.to_string())]),
            fault => return fault.to_string(),
        };
        let rendered = translate(template);
        let mut output = String::with_capacity(rendered.len());
        let mut last = 0;
        let mut opening = None;
        for (index, ch) in rendered.char_indices() {
            if ch == '{' && opening.is_none() {
                opening = Some(index);
            } else if ch == '}'
                && let Some(from) = opening.take()
            {
                output.push_str(&rendered[last..from]);
                let token = &rendered[from + 1..index];
                let replacement = fields.iter().find_map(|(key, value)| (*key == token).then_some(value.as_str()));
                output.push_str(replacement.unwrap_or(&rendered[from..=index]));
                last = index + 1;
            }
        }
        output.push_str(&rendered[last..]);
        output
    }
}
