//! baya-pdf-xfa — XFA forms (L3). See the README.
//!
//! A dynamic XFA form is a PDF shell around an XML template; viewers without an XFA engine
//! show its one placeholder page ("requires Adobe Reader"). This crate reads the template,
//! lays it out and writes ordinary pages and AcroForm fields into the document, so the rest
//! of Baya PDF (rendering, filling, saving, printing, tools) works on it unchanged.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod data;
pub mod fixtures;
pub mod image;
pub mod layout;
pub mod linked_images;
pub mod model;
pub mod packets;
pub mod parse;
pub mod pdf;
pub mod picture;
mod proto;
pub mod script;
pub mod text;
mod traverse;
mod xml;

use craft_pdf::cos::Document;

/// Maximum element nesting admitted by the XML reader.
pub(crate) const MAX_XML_DEPTH: usize = 1_024;

/// Scan XML tokens without building a tree. Readers handle syntax errors themselves.
pub(crate) fn xml_nesting_depth(text: &str) -> usize {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(text);
    let (mut open, mut peak) = (0usize, 0usize);
    loop {
        match reader.read_event() {
            Ok(Event::Start(_)) => {
                open += 1;
                peak = peak.max(open);
            }
            Ok(Event::Empty(_)) => peak = peak.max(open + 1),
            Ok(Event::End(_)) => open = open.saturating_sub(1),
            Ok(Event::Eof) | Err(_) => return peak,
            _ => {}
        }
    }
}

pub use data::{DataImport, ImportNode, export_data, import_data, parse_data_file, write_data_image};
pub use data::{
    DataNode, DataOp, DataPath, DatasetsWrite, FieldData, FieldDatum, add_data_instances, build_data, clear_password_values, data_path,
    has_password_values, iso_to_pattern, parse_datasets, pattern_to_iso, radio_dataset_value, radio_state_for_item, read_values, read_values_with,
    remove_data_instance, som_to_path, write_data_ops, write_data_value, write_datasets, write_datasets_reusing, write_datasets_with,
};
pub use layout::{Action, BorderShape, Form, Item, MAX_PAGES, Page, Widget, WidgetKind, formatted_value, layout};
pub use packets::{Encoding, Packets, decode as decode_packet, encode as encode_packet, read_packets};
pub use parse::{measure, numbers_pages, parse};
pub use pdf::{AREA_KEY, CLICK_KEY, DATE_KEY, LAYOUT_KEY, NODE_KEY, SOM_KEY, Stripped, XfaShape, existing_layout, strip, xfa_shape};
pub use picture::typed_date;
pub use script::{
    FormNode, LiveForm, MAX_FORM_NODES, NodeKind, OVERRIDES_KEY, Overrides, ScriptEvent, apply_overrides, data_of, embedded_fields,
    field_grows_with_text, field_is_embedded, field_objects_by_som, fields_by_som, form_tree, form_tree_paged, has_focus_scripts, has_scripts,
    overrides, page_area_uses, path_is_embedded, refresh_value, rerender, reset_default, set_overrides, template_of,
};

#[derive(Debug, thiserror::Error)]
pub enum XfaError {
    #[error("the document is not an XFA form")]
    NotXfa,
    #[error("the XFA template could not be read: {0}")]
    Malformed(String),
    #[error("{0}")]
    TooLarge(String),
    #[error("{0}")]
    Cos(#[from] craft_pdf::cos::CosError),
}

/// What laying out a form produced.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub pages: usize,
    pub fields: usize,
    /// Template bytes read.
    pub template_bytes: usize,
    /// What was approximated or left out, for the user.
    pub warnings: Vec<String>,
}

/// Is this a dynamic XFA form still showing its placeholder pages (one Baya PDF has not laid
/// out yet)? That is a form that asks to be laid out (`/NeedsRendering`), one with no fields of
/// its own, or one a viewer saved with its pages drawn whose configuration says it must be
/// rendered dynamically (`<dynamicRender>required</dynamicRender>`): its fields live in the
/// template. A signature on such a form covers the pages as saved, so a signed one is left as it
/// is: laying it out would change what was signed.
pub fn is_dynamic(doc: &Document) -> bool {
    existing_layout(doc).is_none() && read_packets(doc).ok().flatten().is_some_and(|packets| dynamic_packets(doc, &packets))
}

fn dynamic_packets(doc: &Document, packets: &Packets) -> bool {
    packets.needs_rendering || !packets.has_fields || packets::requires_dynamic_render(&packets.xdp) && !packets::has_signature(doc)
}

/// Lay a template packet (or whole XDP, whose datasets then fill the fields) out.
pub fn layout_xml(xml: &str) -> Result<Form, XfaError> {
    let source = parse::open_packet(xml)?;
    let (tpl, warnings) = parse::template_from_xml(&source)?;
    let data = data::dataset_from_xml(&source, false);
    drop(source);
    let mut form = layout(&tpl, data.as_ref())?;
    form.warnings.splice(0..0, warnings);
    Ok(form)
}

fn read_template(doc: &Document, xml: &str) -> Result<(model::Template, Vec<String>, xml::Document), XfaError> {
    if xml.trim().is_empty() {
        return Err(XfaError::Malformed("the XFA packets hold no template".into()));
    }
    let source = parse::open_packet(xml)?;
    let (mut template, mut warnings) = parse::template_from_xml(&source)?;
    warnings.extend(linked_images::resolve(&mut template, doc));
    Ok((template, warnings, source))
}

/// Lay a dynamic XFA form out into its own document: its placeholder pages are replaced by the
/// laid-out pages and its fields join the AcroForm, holding the values of the datasets packet.
/// The XFA packets stay, so Adobe's viewers keep rendering it their way. Widget appearances are
/// left for the forms layer to generate.
pub fn render_into(doc: &mut Document) -> Result<Report, XfaError> {
    if existing_layout(doc).is_some() {
        return Err(XfaError::NotXfa);
    }
    let packets = read_packets(doc).ok().flatten().filter(|packets| dynamic_packets(doc, packets)).ok_or(XfaError::NotXfa)?;
    let (tpl, parse_warnings, source) = read_template(doc, &packets.xdp)?;
    let data = data::dataset_from_xml(&source, false);
    drop(source);
    let ov = overrides(doc);
    let laid = (!ov.is_empty()).then(|| apply_overrides(&tpl, &ov));
    let mut form = layout::layout_with_overrides(laid.as_ref().unwrap_or(&tpl), data.as_ref(), &ov)?;
    form.warnings.splice(0..0, parse_warnings);
    if form.pages.is_empty() {
        return Err(XfaError::Malformed("the template laid out to no pages".into()));
    }
    let written = pdf::write_form(doc, &form)?;
    let mut warnings = form.warnings;
    warnings.extend(written.warnings);
    if written.usage_rights {
        warnings.push(crate::pdf::USAGE_RIGHTS_REMOVED.into());
    }
    warnings.dedup();
    Ok(Report { pages: written.pages, fields: written.fields, template_bytes: packets.xdp.len(), warnings })
}

#[cfg(test)]
mod break_tests;

#[cfg(test)]
mod repeat_tests;

#[cfg(test)]
mod table_repeat_tests;

#[cfg(test)]
mod tests;
