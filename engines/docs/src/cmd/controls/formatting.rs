use std::sync::Arc;

use skaf_docs_model::{
    Document,
    control::ControlRange,
    props::{CharProps, Rgb, TextColor},
    styles::{Style, StyleKind},
};

use super::PLACEHOLDER_STYLE;

const STYLE_NAME: &str = "Placeholder Text";

fn placeholder_id(doc: &Document) -> &str {
    doc.styles
        .styles
        .iter()
        .find_map(|style| (style.kind == StyleKind::Character && style.name.eq_ignore_ascii_case(STYLE_NAME)).then_some(style.id.as_str()))
        .unwrap_or(PLACEHOLDER_STYLE)
}

pub(super) fn real_text(doc: &Document, props: &CharProps) -> CharProps {
    let mut format = props.clone();
    if let Some(id) = props.style.as_deref()
        && (id == PLACEHOLDER_STYLE || id == placeholder_id(doc))
    {
        format.style = None;
    }
    format
}

pub(super) fn hint(doc: &mut Document, mut format: CharProps) -> CharProps {
    let id = placeholder_id(doc).to_owned();
    if doc.styles.get(&id).is_none() {
        let style = Style {
            id: PLACEHOLDER_STYLE.to_owned(),
            name: STYLE_NAME.to_owned(),
            kind: StyleKind::Character,
            based_on: Some("DefaultParagraphFont".to_owned()),
            chr: CharProps { color: Some(TextColor::explicit(Rgb(102, 102, 102))), ..CharProps::default() },
            priority: Some(99),
            builtin: true,
            ..Style::default()
        };
        Arc::make_mut(&mut doc.styles).styles.push(style);
    }
    format.style = Some(id);
    format.link = None;
    format
}

pub(super) fn initial(doc: &Document, selected: &ControlRange) -> CharProps {
    let offset = if selected.is_empty() { selected.start.off } else { selected.content_start().off };
    doc.para_at(&selected.start).map(|para| real_text(doc, para.props_of_char(offset))).unwrap_or_default()
}

pub(super) fn replacement(doc: &Document, selected: &ControlRange) -> CharProps {
    if selected.control.showing_placeholder
        && let Some(format) = &selected.control.run_props
    {
        return real_text(doc, format);
    }
    let mut format = initial(doc, selected);
    if selected.control.showing_placeholder {
        format.style = None;
    }
    format
}
