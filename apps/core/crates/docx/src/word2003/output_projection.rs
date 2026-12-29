//! Older Word XML can keep the display text of an opaque record without
//! carrying its package-specific markup.
use super::{DocxError, Result};
use document::{
    Block, Blocks, CharProps, Document, InlineObject, Paragraph,
    para::{COLUMN_BREAK, OBJ, PAGE_BREAK},
};
use std::sync::Arc;

fn unsupported_character(ch: char) -> bool {
    !xml_tree::is_xml_char(ch) && !matches!(ch, PAGE_BREAK | COLUMN_BREAK)
}

fn clean_size(style: &mut CharProps) {
    for slot in [&mut style.size, &mut style.size_cs] {
        if slot.is_some_and(|value| !value.is_finite()) {
            *slot = None;
        }
    }
}

fn opaque_view(object: &InlineObject) -> Option<&str> {
    let InlineObject::Opaque { format, xml, text } = object else { return None };
    if format != "docx" || xml.len() > 64 << 10 {
        return None;
    }
    let mut parser = xml_tree::Options::default().strict();
    parser.doctype = xml_tree::Doctype::Reject;
    parser.limits.max_depth = 2;
    parser.limits.max_elements = 2;
    let root = parser.parse(xml.as_bytes()).ok()?;
    let mut records = root.elements();
    let value = records.next()?;
    (root.is("w:r")
        && root.attrs.is_empty()
        && records.next().is_none()
        && value.is("w:t")
        && value.attrs.iter().all(|(key, _)| key == "xml:space")
        && value.elements().next().is_none()
        && value.text() == text.as_str())
    .then_some(text)
}

fn needs_projection(source: &Paragraph) -> bool {
    let invalid_size = |style: &CharProps| [style.size, style.size_cs].into_iter().flatten().any(|v| !v.is_finite());
    source.objects.iter().any(|object| opaque_view(object).is_some())
        || source.text.chars().any(unsupported_character)
        || invalid_size(&source.mark)
        || source.runs.iter().any(|r| invalid_size(&r.props))
}

fn push_text(target: &mut Paragraph, text: &str, props: &CharProps) {
    if !text.chars().any(unsupported_character) {
        target.push_text(text, props);
        return;
    }
    let clean: String = text.chars().filter(|&ch| !unsupported_character(ch)).collect();
    target.push_text(&clean, props);
}

fn invalid_paragraph() -> DocxError {
    DocxError::Xml("Inconsistent Word 2003 paragraph records".into())
}

fn convert(source: &Paragraph) -> Result<Paragraph> {
    let mut target = Paragraph::new();
    target.mark = source.mark.clone();
    target.props = source.props.clone();
    target.section = source.section.clone();
    clean_size(&mut target.mark);
    let mut objects = source.objects.iter();
    let mut end = 0;
    for (range, props) in source.run_ranges() {
        end = range.end;
        let text = source.text.get(range).ok_or_else(invalid_paragraph)?;
        let mut style = props.clone();
        clean_size(&mut style);
        for (index, span) in text.split(OBJ).enumerate() {
            if index != 0 {
                let object = objects.next().ok_or_else(invalid_paragraph)?;
                if let Some(display) = opaque_view(object) {
                    push_text(&mut target, display, &style);
                } else {
                    target.push_object(object.clone(), &style);
                }
            }
            push_text(&mut target, span, &style);
        }
    }
    if end != source.text.len() || objects.next().is_some() {
        return Err(invalid_paragraph());
    }
    Ok(target)
}

fn blocks(source: &[Arc<Block>], depth: usize) -> Result<Option<Blocks>> {
    if depth > 24 {
        return Ok(None);
    }
    let mut changed = None;
    for (index, block) in source.iter().enumerate() {
        let replacement = match block.as_ref() {
            Block::Text(p) if needs_projection(p) => Some(Block::Text(convert(p)?)),
            Block::Grid(table) => {
                let mut edited = None;
                for (row_index, row) in table.rows.iter().enumerate() {
                    for (cell_index, cell) in row.cells.iter().enumerate() {
                        if let Some(new) = blocks(&cell.blocks, depth + 1)? {
                            edited.get_or_insert_with(|| table.clone()).rows[row_index].cells[cell_index].blocks = new;
                        }
                    }
                }
                edited.map(Block::Grid)
            }
            Block::Text(_) => None,
        };
        if let Some(value) = replacement {
            changed.get_or_insert_with(|| source.to_vec())[index] = Arc::new(value);
        }
    }
    Ok(changed)
}

pub(super) fn project(source: &Document) -> Result<Option<Document>> {
    let mut target = blocks(&source.body, 0)?.map(|body| {
        let mut copy = source.clone();
        copy.body = body;
        copy
    });
    for (&id, part) in &source.parts {
        if let Some(new) = blocks(&part.blocks, 0)? {
            let destination = target
                .get_or_insert_with(|| source.clone())
                .parts
                .get_mut(&id)
                .ok_or_else(|| DocxError::Xml("The document part is unavailable during export.".into()))?;
            destination.blocks = new;
        }
    }
    Ok(target)
}
