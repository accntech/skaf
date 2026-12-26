//! Explicit block controls surround whole paragraphs or tables. Inline
//! controls must balance inside a single paragraph. Each story has its own
//! stack, including recursively nested table cells.
use super::*;
use skaf_docs_model::{
    ContentControl,
    control::{ControlKind, ControlWrap, MAX_LIST_ITEMS},
};
use skaf_docs_xml::{Doctype, Options};

const LIMIT: usize = 64;
const MS14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
const MS15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";

#[derive(Default)]
pub(super) struct Stack(usize);

impl Stack {
    pub(super) fn start(&mut self, xml: &mut Xml, control: &ContentControl) -> bool {
        if self.0 == LIMIT || !open(xml, control) {
            return false;
        }
        self.0 += 1;
        true
    }

    pub(super) fn before(&mut self, xml: &mut Xml, wrap: &ControlWrap) -> bool {
        wrap.open.iter().all(|c| self.start(xml, c))
    }

    pub(super) fn finish(&mut self, xml: &mut Xml, n: u32) -> bool {
        let Some(next) = self.0.checked_sub(n as usize) else { return false };
        for _ in next..self.0 {
            xml.close();
            xml.close();
        }
        self.0 = next;
        true
    }

    pub(super) fn vacant(&self) -> bool {
        self.0 == 0
    }
}

// A control condition may survive in the editor as Word markup. Never
// append raw markup from the model. Accept only known property elements
// and let the XML writer quote each attribute.
fn property(xml: &mut Xml, data: &str) -> bool {
    if data.len() > 32 * 1024 {
        return false;
    }
    let options = Options { doctype: Doctype::Reject, ..Options::default().strict() };
    let Ok(node) = options.parse(data.as_bytes()) else { return false };
    let allowed: &[&str] = match node.name.as_str() {
        "w:dataBinding" | "w15:dataBinding" => &["w:prefixMappings", "w:xpath", "w:storeItemID", "w16sdtdh:storeItemChecksum"],
        "w15:appearance" => &["w15:val"],
        "w15:color" => &["w:val", "w:themeColor", "w:themeTint", "w:themeShade"],
        _ => return false,
    };
    if !node.children.is_empty() || node.attrs.iter().any(|(name, _)| !allowed.contains(&name.as_str())) {
        return false;
    }
    let mut tag = xml.tag(&node.name);
    for (key, text) in &node.attrs {
        tag = tag.attr(key, text);
    }
    tag.empty();
    true
}

fn option(xml: &mut Xml, key: &str, value: &str) {
    if !value.is_empty() {
        formatting::val(xml, key, value);
    }
}

fn open(xml: &mut Xml, c: &ContentControl) -> bool {
    if c.radio.is_some()
        || c.form_size.is_some()
        || c.form_raise.is_some()
        || !c.form_xml.is_empty()
        || !c.rpr_xml.is_empty() && c.run_props.is_none()
        || c.extra.len() > 32
    {
        return false;
    }
    xml.open("w:sdt", &[]);
    if let Some(allow) = c.formatting_allowed {
        xml.tag("w:sdtPr").attr("w16sdtfl:formattingAllowed", if allow { "1" } else { "0" }).open();
    } else {
        xml.open("w:sdtPr", &[]);
    }
    if let Some(props) = &c.run_props {
        let mut out = Xml::new();
        if !formatting::character(&mut out, props, false) {
            return false;
        }
        let data = out.into_bytes();
        if !c.rpr_xml.is_empty() && c.rpr_xml.as_bytes() != data && crate::input::control_run(&c.rpr_xml, false).as_ref() != Some(props) {
            return false;
        }
        xml.raw(std::str::from_utf8(&data).unwrap_or_default());
    }
    option(xml, "w:alias", &c.title);
    option(xml, "w:tag", &c.tag);
    if let Some(id) = c.id {
        formatting::val(xml, "w:id", id);
    }
    if let Some(lock) = c.lock.ooxml() {
        formatting::val(xml, "w:lock", lock);
    }
    if !c.placeholder.is_empty() {
        xml.open("w:placeholder", &[]);
        formatting::val(xml, "w:docPart", &c.placeholder);
        xml.close();
    }
    if c.showing_placeholder {
        xml.empty("w:showingPlcHdr", &[]);
    }
    if c.temporary {
        xml.empty("w:temporary", &[]);
    }
    if !c.extra.iter().all(|el| property(xml, el)) {
        return false;
    }
    match &c.kind {
        ControlKind::RichText => {}
        ControlKind::Picture => xml.empty("w:picture", &[]),
        ControlKind::Text { multi_line } => xml.tag("w:text").attr_opt("w:multiLine", multi_line.then_some(1)).empty(),
        ControlKind::Date { full_date, format, lid, calendar, store_as } => {
            xml.tag("w:date").attr_opt("w:fullDate", (!full_date.is_empty()).then_some(full_date)).open();
            for (tag, text) in [("w:dateFormat", format), ("w:lid", lid), ("w:storeMappedDataAs", store_as), ("w:calendar", calendar)] {
                option(xml, tag, text);
            }
            xml.close();
        }
        ControlKind::CheckBox { checked, checked_char, unchecked_char, checked_font, unchecked_font } => {
            xml.open("w14:checkbox", &[]);
            xml.tag("w14:checked").attr("w14:val", u8::from(*checked)).empty();
            for (name, ch, font) in [("w14:checkedState", checked_char, checked_font), ("w14:uncheckedState", unchecked_char, unchecked_font)] {
                if u32::from(*ch) > 0xffff {
                    return false;
                }
                xml.tag(name)
                    .attr("w14:val", format_args!("{:04X}", u32::from(*ch)))
                    .attr_opt("w14:font", (!font.is_empty()).then_some(font))
                    .empty();
            }
            xml.close();
        }
        ControlKind::DropDown { items, last_value } | ControlKind::ComboBox { items, last_value } => {
            if items.len() > MAX_LIST_ITEMS {
                return false;
            }
            let kind = if matches!(c.kind, ControlKind::ComboBox { .. }) { "w:comboBox" } else { "w:dropDownList" };
            xml.tag(kind).attr_opt("w:lastValue", (!last_value.is_empty()).then_some(last_value)).open();
            for item in items {
                xml.tag("w:listItem").attr("w:displayText", item.display()).attr("w:value", item.stored_value()).empty();
            }
            xml.close();
        }
        ControlKind::Gallery { list, gallery, category, unique } => {
            xml.open(if *list { "w:docPartList" } else { "w:docPartObj" }, &[]);
            option(xml, "w:docPartGallery", gallery);
            option(xml, "w:docPartCategory", category);
            if *unique {
                xml.empty("w:docPartUnique", &[]);
            }
            xml.close();
        }
        ControlKind::RepeatingSection { title, no_insert_delete } => {
            xml.open("w15:repeatingSection", &[]);
            option(xml, "w15:sectionTitle", title);
            if *no_insert_delete {
                xml.empty("w15:doNotAllowInsertDeleteSection", &[]);
            }
            xml.close();
        }
        ControlKind::RepeatingSectionItem => xml.empty("w15:repeatingSectionItem", &[]),
    }
    xml.close();
    match c.end_pr_xml.as_str() {
        "" => (),
        "<w:sdtEndPr/>" => xml.empty("w:sdtEndPr", &[]),
        value => {
            let Some(props) = crate::input::control_run(value, true) else {
                return false;
            };
            xml.open("w:sdtEndPr", &[]);
            if !formatting::character(xml, &props, false) {
                return false;
            }
            xml.close();
        }
    }
    xml.open("w:sdtContent", &[]);
    true
}

pub(super) const NAMESPACES: &[(&str, &str)] = &[
    ("xmlns:w14", MS14),
    ("xmlns:w15", MS15),
    ("xmlns:mc", "http://schemas.openxmlformats.org/markup-compatibility/2006"),
    ("xmlns:w16sdtfl", "http://schemas.microsoft.com/office/word/2024/wordml/sdtformatlock"),
    ("xmlns:w16sdtdh", "http://schemas.microsoft.com/office/word/2020/wordml/sdtdatahash"),
    ("mc:Ignorable", "w14 w15 w16sdtfl w16sdtdh"),
];

pub(super) fn present(blocks: &[std::sync::Arc<Block>], depth: usize) -> bool {
    depth <= MAX_BLOCK_DEPTH
        && blocks.iter().any(|block| match block.as_ref() {
            Block::Text(para) => para.objects.iter().any(|item| matches!(item, InlineObject::ControlStart { .. })),
            Block::Grid(table) => {
                !table.boundary.markers().is_empty()
                    || table.rows.iter().any(|row| {
                        !row.boundary.markers().is_empty()
                            || row.cells.iter().any(|cell| !cell.boundary.markers().is_empty() || present(&cell.blocks, depth + 1))
                    })
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_docs_model::para_block;

    #[test]
    fn nested_controls_round_trip_without_a_compatibility_writer() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut document = Document::new();
        let mut paragraph = Paragraph::default();
        for block in [true, false] {
            let control = ContentControl {
                block,
                title: if block { "Outer" } else { "Inner" }.into(),
                id: Some(if block { 8 } else { 9 }),
                ..Default::default()
            };
            paragraph.push_object(InlineObject::ControlStart { control: Box::new(control) }, &CharProps::default());
        }
        paragraph.push_text("Field value", &CharProps::default());
        for _ in 0..2 {
            paragraph.push_object(InlineObject::ControlEnd, &CharProps::default());
        }
        document.body = vec![para_block(paragraph)];
        let package = write_as(&document, Flavor::Document)?.ok_or("declined direct save")?;
        let reopened = crate::input::read(&package).ok_or("declined direct import")?;
        let paragraph = reopened.body[0].as_para().ok_or("missing paragraph")?;
        assert!(paragraph.text.contains("Field value"));
        assert!(
            matches!(&paragraph.objects[..],[InlineObject::ControlStart{control:a},InlineObject::ControlStart{control:b},InlineObject::ControlEnd,InlineObject::ControlEnd] if a.block && !b.block && a.title=="Outer" && b.title=="Inner")
        );
        Ok(())
    }

    #[test]
    fn unknown_or_structural_extension_markup_is_declined() {
        let mut xml = Xml::new();
        for fragment in ["<w:dataBinding><w:p/></w:dataBinding>", "<w15:appearance bad='abc'/>", "<!DOCTYPE w:color><w:color/>"] {
            assert!(!property(&mut xml, fragment));
        }
        assert!(xml.as_str().is_empty());
    }
}

#[derive(Clone, Copy)]
pub(super) enum Marker {
    Inline,
    Outer,
    Omit,
}

#[derive(Default)]
pub(super) struct Placement<'a> {
    pub(super) opens: Vec<&'a ContentControl>,
    pub(super) closes: u32,
    pub(super) markers: Vec<(usize, Marker)>,
}

pub(super) fn placements<'a>(blocks: impl IntoIterator<Item = &'a Block>) -> std::collections::HashMap<usize, Placement<'a>> {
    use skaf_docs_model::control::{ControlBoundary, ControlEvent};
    let mut events = Vec::new();
    for (block, item) in blocks.into_iter().enumerate() {
        match item {
            Block::Text(p) if !p.objects.is_empty() => events.extend(markers(p, block)),
            Block::Text(_) => {}
            Block::Grid(t) => {
                events.extend(t.boundary.markers().open.iter().map(|control| ControlEvent::open(ControlBoundary::Table { block }, control)));
                events.extend(std::iter::repeat_n(
                    ControlEvent::close(ControlBoundary::Table { block }),
                    t.boundary.markers().end_markers.visible(65) as usize,
                ));
            }
        }
    }
    position_controls(&events)
}

pub(super) fn single_paragraph(p: &Paragraph) -> Placement<'_> {
    if p.objects.is_empty() {
        return Placement::default();
    }
    let events: Vec<_> = markers(p, 0).collect();
    position_controls(&events).remove(&0).unwrap_or_default()
}

fn markers(p: &Paragraph, block: usize) -> impl Iterator<Item = skaf_docs_model::control::ControlEvent<'_>> {
    use skaf_docs_model::control::{ControlBoundary, ControlEvent};
    p.objects_with_offsets().filter_map(move |(offset, object)| match object {
        InlineObject::ControlStart { control } => Some(ControlEvent::open(ControlBoundary::Text { block, offset }, control)),
        InlineObject::ControlEnd => Some(ControlEvent::close(ControlBoundary::Text { block, offset })),
        _ => None,
    })
}

// One pass classifies paired markers and another preserves their original order.
// Controls spanning paragraphs always need block-level Word markup.
fn position_controls<'a>(events: &[skaf_docs_model::control::ControlEvent<'a>]) -> std::collections::HashMap<usize, Placement<'a>> {
    use skaf_docs_model::control::pair_events;
    let mut placements = std::collections::HashMap::<usize, Placement<'a>>::new();
    if events.is_empty() {
        return placements;
    }
    let (pairs, _) = pair_events(events);
    let mut placement = vec![Marker::Omit; events.len()];
    for (open, close, _) in pairs {
        let (opening, closing) = (events[open], events[close]);
        let Some(control) = opening.control() else { continue };
        let outer = opening.off().is_none() || closing.off().is_none() || opening.block() != closing.block() || control.block;
        let marker = if outer { Marker::Outer } else { Marker::Inline };
        placement[open] = marker;
        placement[close] = marker;
    }
    for (event, marker) in events.iter().zip(placement) {
        let entry = placements.entry(event.block()).or_default();
        if let Some(offset) = event.off() {
            entry.markers.push((offset, marker));
        }
        if matches!(marker, Marker::Outer) {
            if let Some(control) = event.control() {
                entry.opens.push(control);
            } else {
                entry.closes = entry.closes.saturating_add(1);
            }
        }
    }
    placements
}

// Keep form package metadata together before optional story and media parts.
pub(super) const PACKAGE_ORDER: &[&str] = &[
    "_rels/.rels",
    "word/document.xml",
    "word/_rels/document.xml.rels",
    "word/styles.xml",
    "word/settings.xml",
    "word/theme/theme1.xml",
    "word/fontTable.xml",
    "docProps/core.xml",
    "docProps/app.xml",
];

/// Form controls can accept text styled from the document defaults even if no
/// current run names that face, so include the default and theme font families
/// in the table. Preserve an existing table with its embedding relationships.
pub(super) fn attach_fonts(document: &Document, package: &mut PackageOut, links: &mut RelsOut) {
    if links.items.iter().any(|rel| rel.ty.ends_with("/fontTable")) {
        return;
    }
    let mut names = std::collections::BTreeSet::new();
    let filter_name = |name: &str| !name.is_empty() && name.len() <= 256 && !name.chars().any(char::is_control);
    for font in [&document.settings.major_font, &document.settings.minor_font] {
        if filter_name(font) {
            names.insert(font.as_str());
        }
    }
    for props in std::iter::once(&document.styles.default_chr).chain(document.styles.styles.iter().map(|style| &style.chr)) {
        for font in [&props.font, &props.font_cs, &props.font_ea, &props.sym_font].into_iter().flatten() {
            if names.len() < 256 && filter_name(font) {
                names.insert(font.as_str());
            }
        }
    }
    let roman: HashSet<_> = document.settings.roman_fonts.iter().map(String::as_str).collect();
    for &font in &roman {
        if names.len() < 256 && filter_name(font) {
            names.insert(font);
        }
    }
    let mut font_table = Xml::document();
    font_table.open("w:fonts", &[("xmlns:w", WORD)]);
    for font in names {
        let entry = font_table.tag("w:font").attr("w:name", font);
        if roman.contains(font) || font.eq_ignore_ascii_case("Arial") {
            entry.open();
            formatting::val(&mut font_table, "w:family", if roman.contains(font) { "roman" } else { "swiss" });
            font_table.close();
        } else {
            entry.empty();
        }
    }
    font_table.close();
    package.xml_part("word/fontTable.xml", "application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml", font_table.into_bytes());
    links.add("fontTable", "fontTable.xml", false);
}
