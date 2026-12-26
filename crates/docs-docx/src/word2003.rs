//! Bridge between Word 2003's single XML file and the shared DOCX codec.
use crate::DocxError;
use skaf_docs_xml::{Canonical, Doctype, El, Options, Writer};

mod input;
mod output;
mod output_projection;
pub(super) use input::read;
pub(super) use output::write;

type Result<T> = std::result::Result<T, DocxError>;
const MAIN: &str = "word/document.xml";
const OLD_WORD: &str = "http://schemas.microsoft.com/office/word/2003/wordml";
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const RELS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const AUX: &str = "http://schemas.microsoft.com/office/word/2003/auxHint";
const AML: &str = "http://schemas.microsoft.com/aml/2001/core";
const VML: &str = "urn:schemas-microsoft-com:vml";
const OFFICE: &str = "urn:schemas-microsoft-com:office:office";
const LEGACY: &[(&str, &str)] = &[("w", OLD_WORD), ("wx", AUX), ("aml", AML), ("v", VML), ("o", OFFICE)];
const MODERN: &[(&str, &str)] = &[
    ("w", WORD),
    ("r", RELS),
    ("v", VML),
    ("o", OFFICE),
    ("wp", "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"),
    ("a", "http://schemas.openxmlformats.org/drawingml/2006/main"),
    ("pic", "http://schemas.openxmlformats.org/drawingml/2006/picture"),
    ("m", "http://schemas.openxmlformats.org/officeDocument/2006/math"),
    ("mc", "http://schemas.openxmlformats.org/markup-compatibility/2006"),
    ("cp", "http://schemas.openxmlformats.org/package/2006/metadata/core-properties"),
    ("dc", "http://purl.org/dc/elements/1.1/"),
    ("dcterms", "http://purl.org/dc/terms/"),
];
const CORE: &[(&str, &str)] = &[
    ("o:Title", "dc:title"),
    ("o:Subject", "dc:subject"),
    ("o:Author", "dc:creator"),
    ("o:Keywords", "cp:keywords"),
    ("o:Description", "dc:description"),
    ("o:Category", "cp:category"),
    ("o:LastAuthor", "cp:lastModifiedBy"),
    ("o:Revision", "cp:revision"),
    ("o:Created", "dcterms:created"),
    ("o:LastSaved", "dcterms:modified"),
];

const TAGS: &[(&str, &str)] = &[
    ("w:listPr", "w:numPr"),
    ("w:ilfo", "w:numId"),
    ("w:listDef", "w:abstractNum"),
    ("w:list", "w:num"),
    ("w:ilst", "w:abstractNumId"),
    ("w:plt", "w:multiLevelType"),
    ("w:vmerge", "w:vMerge"),
    ("w:hmerge", "w:hMerge"),
    ("w:sz-cs", "w:szCs"),
    ("w:b-cs", "w:bCs"),
    ("w:i-cs", "w:iCs"),
    ("w:brdr", "w:pBdr"),
];
const ATTRS: &[(&str, &str)] = &[
    ("w:first-line", "w:firstLine"),
    ("w:line-rule", "w:lineRule"),
    ("w:h-ansi", "w:hAnsi"),
    ("w:fareast", "w:eastAsia"),
    ("w:font-hint", "w:hint"),
    ("w:listDefId", "w:abstractNumId"),
    ("w:ilfo", "w:numId"),
];

fn invalid(reason: impl ToString) -> DocxError {
    DocxError::Xml(reason.to_string())
}

fn limit() -> DocxError {
    DocxError::Limit("Word 2003 XML exceeds the conversion limit".into())
}

fn options<'a>(canon: &'a Canonical<'a>) -> Options<'a> {
    let mut opts = Options::canonical(canon).strict();
    opts.doctype = Doctype::Reject;
    opts.limits.max_input = crate::MAX_XML_FILE;
    opts.limits.max_depth = 192;
    opts.limits.max_elements = 1_000_000;
    opts
}

fn xml(root: &El) -> Vec<u8> {
    let mut out = Writer::document();
    out.tree(root);
    out.into_bytes()
}

fn root(name: &str, namespaces: &[(&str, &str)]) -> El {
    let mut el = El::new(name);
    el.attrs = namespaces.iter().map(|(prefix, uri)| (format!("xmlns:{prefix}"), (*uri).to_owned())).collect();
    el
}

fn names(el: &mut El, import: bool) {
    let mapped = |pairs: &[(&str, &str)], name: &str| {
        pairs.iter().find_map(|&(old, new)| if import { (name == old).then_some(new.to_owned()) } else { (name == new).then_some(old.to_owned()) })
    };
    if let Some(name) = mapped(TAGS, &el.name) {
        el.name = name;
    }
    el.attrs.retain(|(key, _)| !key.starts_with("xmlns") && !key.starts_with("?:"));
    for (key, _) in &mut el.attrs {
        if let Some(name) = mapped(ATTRS, key) {
            *key = name;
        }
    }
}

fn entry(name: &str, id: &str) -> El {
    El::new(name).with_attr("w:id", id)
}

const FORMATS: &[(u8, &str)] = &[
    (0, "decimal"),
    (1, "upperRoman"),
    (2, "lowerRoman"),
    (3, "upperLetter"),
    (4, "lowerLetter"),
    (5, "ordinal"),
    (6, "cardinalText"),
    (7, "ordinalText"),
    (8, "hex"),
    (9, "chicago"),
    (10, "ideographDigital"),
    (11, "japaneseCounting"),
    (12, "aiueo"),
    (13, "iroha"),
    (14, "decimalFullWidth"),
    (15, "decimalHalfWidth"),
    (16, "japaneseLegal"),
    (17, "japaneseDigitalTenThousand"),
    (18, "decimalEnclosedCircle"),
    (19, "decimalFullWidth2"),
    (20, "aiueoFullWidth"),
    (21, "irohaFullWidth"),
    (22, "decimalZero"),
    (23, "bullet"),
    (24, "ganada"),
    (25, "chosung"),
    (26, "decimalEnclosedFullstop"),
    (27, "decimalEnclosedParen"),
    (28, "decimalEnclosedCircleChinese"),
    (29, "ideographEnclosedCircle"),
    (30, "ideographTraditional"),
    (31, "ideographZodiac"),
    (32, "ideographZodiacTraditional"),
    (33, "taiwaneseCounting"),
    (34, "ideographLegalTraditional"),
    (35, "taiwaneseCountingThousand"),
    (36, "taiwaneseDigital"),
    (37, "chineseCounting"),
    (38, "chineseLegalSimplified"),
    (39, "chineseCountingThousand"),
    (40, "koreanDigital"),
    (41, "koreanCounting"),
    (42, "koreanLegal"),
    (43, "koreanDigital2"),
    (44, "hebrew1"),
    (45, "arabicAlpha"),
    (46, "hebrew2"),
    (47, "arabicAbjad"),
    (48, "hindiVowels"),
    (49, "hindiConsonants"),
    (50, "hindiNumbers"),
    (51, "hindiCounting"),
    (52, "thaiLetters"),
    (53, "thaiNumbers"),
    (54, "thaiCounting"),
    (55, "vietnameseCounting"),
    (255, "none"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::{CharProps, Document, InlineObject, Paragraph, PartKind, para::NoteKind, para_block};

    #[test]
    fn shared_note_round_trip_preserves_both_references() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut document = Document::new();
        let part = document.try_add_part(PartKind::Footnote, Document::from_text("Same note").body)?;
        let mut p = Paragraph::with_text("Ref", CharProps::default());
        for _ in 0..2 {
            p.insert_object(p.len(), InlineObject::NoteRef { kind: NoteKind::Footnote, id: part, custom: String::new() }, &CharProps::default())?;
        }
        document.body = vec![para_block(p)];

        let bytes = write(&document)?;
        let parsed = read(&bytes)?;
        let refs: Vec<_> = parsed
            .body
            .iter()
            .filter_map(|b| b.as_para())
            .flat_map(|p| &p.objects)
            .filter_map(|obj| match obj {
                InlineObject::NoteRef { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0], refs[1]);
        Ok(())
    }

    #[test]
    fn xml_import_rejects_entities_and_excessive_nesting() {
        let dtd = format!(
            r#"<!DOCTYPE w:wordDocument [<!ENTITY a SYSTEM "file:///example">]><w:wordDocument xmlns:w="{OLD_WORD}"><w:body/></w:wordDocument>"#
        );
        assert!(read(dtd.as_bytes()).is_err());
        let deep =
            format!(r#"<w:wordDocument xmlns:w="{OLD_WORD}"><w:body>{}{}</w:body></w:wordDocument>"#, "<w:x>".repeat(256), "</w:x>".repeat(256));
        assert!(matches!(read(deep.as_bytes()), Err(DocxError::Limit(_))));
    }
}
