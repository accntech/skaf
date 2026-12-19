//! Map supported Office extensions to editors without depending on a desktop platform.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficeKind {
    Docs,
    Sheets,
    Slides,
}

const FAMILIES: &[OfficeKind] = &[OfficeKind::Docs, OfficeKind::Sheets, OfficeKind::Slides];

impl OfficeKind {
    /// File extensions accepted by this editor's Open dialog.
    pub const fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Docs => skaf_docs::EXTENSIONS,
            Self::Sheets => skaf_sheets::EXTENSIONS,
            Self::Slides => skaf_slides::EXTENSIONS,
        }
    }

    /// Identify the editor and canonical lowercase extension. Check the file signature
    /// separately with [`crate::is_office`] before treating the bytes as an Office file.
    pub fn for_filename(name: &str) -> Option<(Self, &'static str)> {
        let (_, suffix) = name.rsplit_once('.')?;
        FAMILIES.iter().find_map(|&kind| {
            let ext = kind.extensions().iter().copied().find(|ext| ext.eq_ignore_ascii_case(suffix))?;
            Some((kind, ext))
        })
    }
}

/// Keep the public file picker slice in sync with the editors, in registration order.
pub const OFFICE_EXTENSIONS: &[&str] = &{
    const COUNT: usize = skaf_docs::EXTENSIONS.len() + skaf_sheets::EXTENSIONS.len() + skaf_slides::EXTENSIONS.len();
    let mut all = [""; COUNT];
    let mut rest = all.as_mut_slice();
    let mut index = 0;
    while index < FAMILIES.len() {
        let extensions = FAMILIES[index].extensions();
        let (dest, tail) = rest.split_at_mut(extensions.len());
        dest.copy_from_slice(extensions);
        rest = tail;
        index += 1;
    }
    all
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn picker_extensions_route_to_exactly_one_editor() {
        let mut seen = HashSet::new();
        for &kind in FAMILIES {
            for &ext in kind.extensions() {
                assert!(seen.insert(ext), "duplicate extension {ext}");
                let name = format!("report.v2.{}", ext.to_ascii_uppercase());
                assert_eq!(OfficeKind::for_filename(&name), Some((kind, ext)));
                assert!(crate::is_office(&name, b"PK\x03\x04"));
                assert!(!crate::is_office(&name, b"plain text"));
            }
        }
        assert_eq!(seen.len(), OFFICE_EXTENSIONS.len());
        assert!(OFFICE_EXTENSIONS.iter().all(|ext| seen.contains(ext)));
    }

    #[test]
    fn routes_documents_templates_and_slideshows() {
        for (kind, extensions) in [
            (OfficeKind::Docs, "doc docx docm dot dotx dotm odt ott rtf"),
            (OfficeKind::Sheets, "xls xlsx xlsm xlt xltx xltm ods ots"),
            (OfficeKind::Slides, "ppt pptx pptm pot potx potm pps ppsx ppsm odp otp"),
        ] {
            for ext in extensions.split_whitespace() {
                assert_eq!(OfficeKind::for_filename(&format!("test.{ext}")), Some((kind, ext)));
            }
        }
        for name in ["docx", "photo.png", "report.docx.pdf", "notes.txt", "spreadsheet.xlsx.zip"] {
            assert_eq!(OfficeKind::for_filename(name), None);
        }
    }
}
