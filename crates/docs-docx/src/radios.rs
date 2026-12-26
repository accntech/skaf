//! Build the explicitly requested, read-only Word view of ODF radio groups.
use skaf_docs_model::{
    Block, Blocks, ContentControl, ControlKind, ControlLock, Document, InlineObject, Paragraph, control::MAX_CONTROL_TEXT, para::OBJ,
};
use std::sync::Arc;

pub(super) fn project(source: &Document) -> Document {
    let mut document = source.clone();
    blocks(&mut document.body, 0);
    for part in document.parts.values_mut() {
        blocks(&mut part.blocks, 0);
    }
    for entry in &mut document.glossary {
        blocks(&mut entry.blocks, 0);
    }
    for separators in [&mut document.footnote_separators, &mut document.endnote_separators] {
        for story in [&mut separators.separator, &mut separators.continuation_separator, &mut separators.continuation_notice].into_iter().flatten() {
            blocks(story, 0);
        }
    }
    document
}

fn lock(control: &mut ContentControl) {
    control.kind = ControlKind::RichText;
    control.lock = ControlLock::SdtContentLocked;
    control.radio = None;
    control.form_xml.clear();
    control.form_size = None;
    control.form_raise = None;
    control.temporary = false;
    control.showing_placeholder = false;
}

fn blocks(story: &mut Blocks, depth: usize) {
    if depth > skaf_docs_model::table::MAX_TABLE_DEPTH {
        return;
    }
    for block in story {
        match block.as_ref() {
            Block::Text(para) => {
                if !para.objects.iter().any(|object| matches!(object, InlineObject::ControlStart { control } if control.radio_state().is_some())) {
                    continue;
                }
                let mut projection = Paragraph::new();
                projection.props = para.props.clone();
                projection.mark = para.mark.clone();
                projection.section = para.section.clone();
                projection.text.reserve(para.text.len());
                let mut objects = para.objects.iter();
                for (range, format) in para.run_ranges() {
                    let Some(text) = para.text.get(range) else { continue };
                    let mut pieces = text.split(OBJ);
                    projection.push_text(pieces.next().unwrap_or_default(), format);
                    for piece in pieces {
                        if let Some(object) = objects.next() {
                            let mut object = object.clone();
                            let mut title = String::new();
                            if let InlineObject::ControlStart { control } = &mut object
                                && control.radio_state().is_some()
                            {
                                let label = if control.title.is_empty() { &control.tag } else { &control.title };
                                let len = label.floor_char_boundary(label.len().min(4 * MAX_CONTROL_TEXT));
                                title.extend(label[..len].chars().filter(|&ch| ch != OBJ && !ch.is_control()).take(MAX_CONTROL_TEXT));
                                lock(control);
                            }
                            projection.push_object(object, format);
                            if !title.is_empty() {
                                projection.push_text(&title, format);
                                projection.push_text(" ", format);
                            }
                        }
                        projection.push_text(piece, format);
                    }
                }
                *block = Arc::new(Block::Text(projection));
            }
            Block::Grid(_) => {
                let Block::Grid(table) = Arc::make_mut(block) else { continue };
                for control in table.boundary.open_markers_mut() {
                    if control.radio_state().is_some() {
                        lock(control);
                    }
                }
                for row in &mut table.rows {
                    for control in row.boundary.open_markers_mut() {
                        if control.radio_state().is_some() {
                            lock(control);
                        }
                    }
                    for cell in &mut row.cells {
                        for control in cell.boundary.open_markers_mut() {
                            if control.radio_state().is_some() {
                                lock(control);
                            }
                        }
                        blocks(&mut cell.blocks, depth + 1);
                    }
                }
            }
        }
    }
}
