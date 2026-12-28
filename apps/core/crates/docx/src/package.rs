//! File types and diagnostics exposed to the editor.
use crate::{PASSWORD_REQUIRED, WRONG_PASSWORD};

#[derive(Debug, Clone, Copy)]
pub struct AltChunk<'a> {
    pub part: &'a str,
    pub bytes: &'a [u8],
    pub content_type: &'a str,
}

// Each package choice defines both its file suffix and OPC main part.
/// Template behavior and VBA support are independent package properties.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flavor {
    template: bool,
    vba: bool,
}

#[allow(non_upper_case_globals, reason = "Retain the public package names for pattern matching.")]
impl Flavor {
    pub const Document: Self = Self::new(false, false);
    pub const Template: Self = Self::new(true, false);
    pub const MacroDocument: Self = Self::new(false, true);
    pub const MacroTemplate: Self = Self::new(true, true);
    pub const fn new(template: bool, vba: bool) -> Self {
        Self { template, vba }
    }
    pub const fn is_template(self) -> bool {
        self.template
    }
    pub const fn macros(self) -> bool {
        self.vba
    }
    pub fn from_ext(ext: &str) -> Option<Self> {
        let [d, o, kind, encoding] = *ext.as_bytes() else { return None };
        if !d.eq_ignore_ascii_case(&b'd') || !o.eq_ignore_ascii_case(&b'o') {
            return None;
        }
        let template = match kind.to_ascii_lowercase() {
            b'c' => false,
            b't' => true,
            _ => return None,
        };
        let vba = match encoding.to_ascii_lowercase() {
            b'x' => false,
            b'm' => true,
            _ => return None,
        };
        Some(Self::new(template, vba))
    }
    pub const fn extension(self) -> &'static str {
        match (self.template, self.vba) {
            (false, false) => "docx",
            (true, false) => "dotx",
            (false, true) => "docm",
            (true, true) => "dotm",
        }
    }
    pub const fn main_content_type(self) -> &'static str {
        match (self.template, self.vba) {
            (false, false) => "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
            (true, false) => "application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml",
            (false, true) => "application/vnd.ms-word.document.macroEnabled.main+xml",
            (true, true) => "application/vnd.ms-word.template.macroEnabledTemplate.main+xml",
        }
    }
}

#[test]
fn suffixes_round_trip_without_accepting_filenames() {
    for ext in ["docx", "docm", "dotm", "dotx"] {
        let kind = Flavor::from_ext(&ext.to_uppercase()).unwrap();
        assert_eq!(kind.extension(), ext);
        assert_eq!(kind.macros(), ext.ends_with('m'));
        assert!(Flavor::from_ext(&format!("x.{ext}")).is_none());
    }
}

#[derive(Clone, PartialEq, Debug, thiserror::Error)]
pub enum DocxError {
    #[error("Skaf Docs cannot {0} this Word package because it contains an unsupported record")]
    Unsupported(&'static str),
    #[error("This Word preview can only be saved as an unchanged copy of the original package.")]
    ReadOnlyPreview,
    #[error("not a Word document: {0}")]
    NotWord(String),
    #[error("not a Word XML document")]
    NotWordXml,
    #[error("not a valid zip package: {0}")]
    Zip(String),
    #[error("malformed XML: {0}")]
    Xml(String),
    #[error("limit exceeded: {0}")]
    Limit(String),
    #[error("missing part: {0}")]
    MissingPart(String),
    #[error("{PASSWORD_REQUIRED}")]
    PasswordRequired,
    #[error("{WRONG_PASSWORD}")]
    WrongPassword,
    #[error("encrypted document: {0}")]
    Encryption(String),
    #[error("mail merge: {0}")]
    MailMerge(String),
    #[error("DOCX cannot preserve editable radio groups. Save as ODT or explicitly flatten radio controls to text.")]
    RadioControls,
}
