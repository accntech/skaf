//! Evaluate core properties and local bookmark references.
use super::{FieldCode, InlineObject, NumFormat, Pos};
use skaf_docs_layout::fields;
use skaf_docs_model::{CoreProps, Document, Paragraph, Path, StoryRef};

enum Summary {
    Title,
    Subject,
    Author,
    Keywords,
    Comments,
}

impl Summary {
    fn field(code: &str) -> Option<Self> {
        Some(match code {
            "AUTHOR" => Self::Author,
            "COMMENTS" => Self::Comments,
            "KEYWORDS" => Self::Keywords,
            "SUBJECT" => Self::Subject,
            "TITLE" => Self::Title,
            _ => return None,
        })
    }
    fn read(self, props: &CoreProps) -> &str {
        match self {
            Self::Title => &props.title,
            Self::Author => &props.creator,
            Self::Subject => &props.subject,
            Self::Keywords => &props.keywords,
            Self::Comments => &props.description,
        }
    }
    fn write(self, props: &mut CoreProps, value: String) {
        let slot = match self {
            Self::Title => &mut props.title,
            Self::Author => &mut props.creator,
            Self::Subject => &mut props.subject,
            Self::Keywords => &mut props.keywords,
            Self::Comments => &mut props.description,
        };
        *slot = value;
    }
}

pub(super) fn summary_property<'a>(core: &'a CoreProps, field: &str) -> &'a str {
    Summary::field(field).map_or("", |key| key.read(core))
}

pub(super) fn set_summary_property(core: &mut CoreProps, field: &str, value: String) {
    if let Some(key) = Summary::field(field) {
        key.write(core, value);
    }
}

pub(super) fn new_property_value(instr: &str) -> Option<String> {
    let mut value = FieldCode::parse(instr).args.into_iter().next()?;
    if let Some((end, _)) = value.char_indices().nth(255) {
        value.truncate(end);
        value.shrink_to_fit();
    }
    Some(value)
}

pub(super) fn count_text(instr: &str, n: usize) -> String {
    let format = match fields::format_switch(instr) {
        Some(style) if crate::cmd::table_formula::number_format_covers(style, n as f64) => style,
        _ => NumFormat::Decimal,
    };
    fields::field_number(instr, format, n.min(u32::MAX as usize) as u32)
}

pub(super) fn text_result(instr: &str, text: String) -> String {
    fields::apply_case_switch(instr, text)
}

fn argument(source: &str, property: bool) -> Option<String> {
    let start = source.trim_start();
    let token = if let Some(quoted) = start.strip_prefix('"') {
        quoted.split_terminator('"').next()?
    } else {
        let stop = |c: char| if property { matches!(c, ' ' | '\\') } else { c.is_whitespace() };
        start.split_terminator(stop).next()?
    };
    (!token.is_empty()).then(|| token.to_owned())
}

pub(super) fn doc_property_arg(instr: &str) -> Option<String> {
    let source = instr.trim();
    argument(source.get(source.find(char::is_whitespace)?..)?, true)
}

pub fn date_picture(instr: &str) -> Option<String> {
    argument(instr.get(instr.find(r"\@")? + 2..)?, false)
}

pub(super) fn doc_property(doc: &Document, core: &CoreProps, name: &str) -> Option<String> {
    if let Some(value) = doc.custom_prop(name) {
        return Some(value.to_owned());
    }
    let query = name.trim();
    let matches = |keys: &[&str]| keys.iter().any(|alias| query.eq_ignore_ascii_case(alias));
    if matches(&["revision", "revision number", "revisionnumber"]) {
        return Some(core.revision.to_string());
    }
    if matches(&["last saved by", "lastsavedby", "last modified by", "lastmodifiedby"]) {
        return Some(core.last_modified_by.clone());
    }
    if matches(&["category"]) {
        return Some(core.category.clone());
    }
    let key = if matches(&["creator", "author"]) {
        Summary::Author
    } else if matches(&["description", "comments"]) {
        Summary::Comments
    } else if matches(&["title"]) {
        Summary::Title
    } else if matches(&["subject"]) {
        Summary::Subject
    } else if matches(&["keywords"]) {
        Summary::Keywords
    } else {
        return None;
    };
    Some(key.read(core).to_owned())
}

fn closing_offset(para: &Paragraph, after: usize, key: &str) -> Option<usize> {
    para.objects_with_offsets().find_map(|(offset, object)| match object {
        InlineObject::BookmarkEnd { name } if offset > after && name == key => Some(offset),
        _ => None,
    })
}
pub(super) fn bookmark_ends_in_its_paragraph(doc: &Document, name: &str, start: &Pos) -> bool {
    doc.para_at(start).and_then(|p| closing_offset(p, start.off, name)).is_some()
}
pub(super) fn bookmark_text_at(doc: &Document, name: &str, start: &Pos) -> Option<String> {
    let paragraph = doc.para_at(start)?;
    let mut finish = start.clone();
    finish.off = closing_offset(paragraph, start.off, name).unwrap_or_else(|| paragraph.len());
    let text = doc.copy_range(start, &finish).plain_text();
    Some(text.trim().to_owned())
}
pub fn bookmark_text(doc: &Document, name: &str) -> Option<String> {
    let mut location = None;
    doc.visit_paragraphs(StoryRef::Body, |path, paragraph| {
        if location.is_none()
            && let Some((offset, _)) =
                paragraph.objects_with_offsets().find(|(_, object)| matches!(object, InlineObject::BookmarkStart { name: key } if key == name))
        {
            location = Some(Pos::new(StoryRef::Body, Path(path.to_vec()), offset));
        }
    });
    bookmark_text_at(doc, name, &location?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn property_and_picture_arguments_stop_before_the_next_switch() {
        assert_eq!(doc_property_arg(r#" DOCPROPERTY "Cost center" \* Caps"#).as_deref(), Some("Cost center"));
        assert_eq!(date_picture(r#"TIME \@ "dd MMM yyyy" \* Upper"#).as_deref(), Some("dd MMM yyyy"));
        assert_eq!(doc_property_arg(r"DOCPROPERTY \* Caps"), None);
        let title = "树".repeat(256);
        assert_eq!(new_property_value(&format!("TITLE {title}")), Some("树".repeat(255)));
    }

    #[test]
    fn bookmark_end_search_ignores_other_names_and_earlier_ranges() {
        let mut line = Paragraph::new();
        for key in ["finish", "other", "finish"] {
            assert!(line.insert_object(line.len(), InlineObject::BookmarkEnd { name: key.to_owned() }, &Default::default()).is_ok());
        }
        assert_eq!(closing_offset(&line, 0, "finish"), Some(2 * skaf_docs_model::para::OBJ.len_utf8()));
        assert_eq!(closing_offset(&line, 0, "missing"), None);
    }
}
