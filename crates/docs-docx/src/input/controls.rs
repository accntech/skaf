//! Decode Word content controls whose conditions and presentation are modeled.
use super::{El, formatting, toggle};
use skaf_docs_model::{
    ContentControl, ControlKind, ControlLock,
    control::{CHECKED, ListItem, MAX_CONTROL_TEXT, MAX_LIST_ITEMS, UNCHECKED},
};

pub(crate) fn control_run(source: &str, end: bool) -> Option<skaf_docs_model::CharProps> {
    if source.len() > 32768 {
        return None;
    }
    let options = skaf_docs_xml::Options { doctype: skaf_docs_xml::Doctype::Reject, ..skaf_docs_xml::Options::default().strict() };
    let record = options.parse(source.as_bytes()).ok()?;
    let run = match (record.name.as_str(), end) {
        ("w:sdtEndPr", true) => only_child(&record, "w:rPr")?,
        ("w:rPr", false) => &record,
        _ => return None,
    };
    formatting::character(run)
}

pub(crate) const MAX_DEPTH: usize = 64;

pub(super) fn accepts_ignorable(node: &El) -> bool {
    node.attrs.iter().all(|(name, value)| match name.as_str() {
        "mc:Ignorable" => value.split_ascii_whitespace().all(|prefix| matches!(prefix, "w14" | "w15")),
        "xmlns:w14" => value == "http://schemas.microsoft.com/office/word/2010/wordml",
        "xmlns:w15" => value == "http://schemas.microsoft.com/office/word/2012/wordml",
        _ => false,
    })
}

pub(super) fn read(sdt: &El, block: bool) -> Option<(ContentControl, &El)> {
    if !accepts_ignorable(sdt) {
        return None;
    }
    let mut body = sdt.elements();
    let first = body.next()?;
    if first.name == "w:sdtContent" && first.attrs.is_empty() && body.next().is_none() {
        return Some((ContentControl { block, ..Default::default() }, first));
    }
    let props = (first.name == "w:sdtPr").then_some(first)?;
    let formatting_allowed = match props.attrs.as_slice() {
        [] => None,
        [(name, value)] if name == "w16sdtfl:formattingAllowed" => Some(toggle(Some(value))?),
        _ => return None,
    };
    let mut control = ContentControl { block, formatting_allowed, ..Default::default() };
    let mut content = body.next()?;
    if content.name == "w:sdtEndPr" {
        if content.elements().next().is_some() {
            formatting::character(only_child(content, "w:rPr")?)?;
            control.end_pr_xml = content.to_xml();
        } else {
            formatting::leaf(content, &[])?;
            control.end_pr_xml = "<w:sdtEndPr/>".to_owned();
        }
        content = body.next()?;
    }
    if content.name != "w:sdtContent" || !content.attrs.is_empty() || body.next().is_some() {
        return None;
    }
    let mut kind = false;
    for prop in props.elements() {
        match prop.name.as_str() {
            "w:rPr" if control.run_props.is_none() => {
                control.run_props = Some(formatting::character(prop)?);
                control.rpr_xml = prop.to_xml();
            }
            "w:alias" => control.title = text(prop, "w:val")?,
            "w:tag" => control.tag = text(prop, "w:val")?,
            "w:id" => control.id = Some(formatting::value(prop)?.parse().ok()?),
            "w:lock" => {
                let value = formatting::value(prop)?;
                let lock = ControlLock::from_ooxml(value);
                if lock.ooxml() != Some(value) && value != "unlocked" {
                    return None;
                }
                control.lock = lock;
            }
            "w:placeholder" => control.placeholder = text(only_child(prop, "w:docPart")?, "w:val")?,
            "w:showingPlcHdr" => control.showing_placeholder = formatting::flag(prop)?,
            "w:temporary" => control.temporary = formatting::flag(prop)?,
            "w:dataBinding" | "w15:dataBinding" | "w15:appearance" | "w15:color" => {
                let allowed: &[&str] = match prop.name.as_str() {
                    "w:dataBinding" | "w15:dataBinding" => &["w:prefixMappings", "w:xpath", "w:storeItemID", "w16sdtdh:storeItemChecksum"],
                    "w15:appearance" => &["w15:val"],
                    _ => &["w:val", "w:themeColor", "w:themeTint", "w:themeShade"],
                };
                formatting::leaf(prop, allowed)?;
                if control.extra.len() >= 32 || prop.attrs.iter().any(|(_, value)| value.len() > 8192) {
                    return None;
                }
                control.extra.push(prop.to_xml());
            }
            _ if !kind => {
                control.kind = read_kind(prop)?;
                kind = true;
            }
            _ => return None,
        }
    }
    Some((control, content))
}

fn only_child<'a>(node: &'a El, name: &str) -> Option<&'a El> {
    let mut children = node.elements();
    children.next().filter(|child| child.name == name && children.next().is_none() && node.attrs.is_empty())
}

fn text(node: &El, attr: &str) -> Option<String> {
    formatting::leaf(node, &[attr])?;
    bounded(node.attr(attr)?)
}

fn bounded(value: &str) -> Option<String> {
    (value.len() <= 4 * MAX_CONTROL_TEXT).then(|| value.to_owned())
}

fn attr_text(node: &El, attr: &str) -> Option<String> {
    bounded(node.attr(attr).unwrap_or_default())
}

fn child_text(node: &El, name: &str, attr: &str) -> Option<String> {
    node.child(name).map_or_else(|| Some(String::new()), |child| text(child, attr))
}

fn children(node: &El, attrs: &[&str], tags: &[&str]) -> Option<()> {
    if node.attrs.iter().any(|(name, _)| !attrs.contains(&name.as_str()))
        || node.elements().any(|el| !tags.contains(&el.name.as_str()))
        || tags.iter().any(|tag| node.children(*tag).take(2).count() > 1)
    {
        return None;
    }
    Some(())
}

fn read_kind(prop: &El) -> Option<ControlKind> {
    Some(match prop.name.as_str() {
        "w:richText" => {
            formatting::leaf(prop, &[])?;
            ControlKind::RichText
        }
        "w:picture" => {
            formatting::leaf(prop, &[])?;
            ControlKind::Picture
        }
        "w:text" => {
            formatting::leaf(prop, &["w:multiLine"])?;
            ControlKind::Text { multi_line: prop.attr("w:multiLine").map_or(Some(false), |v| toggle(Some(v)))? }
        }
        "w:date" => {
            children(prop, &["w:fullDate"], &["w:dateFormat", "w:lid", "w:calendar", "w:storeMappedDataAs"])?;
            ControlKind::Date {
                full_date: attr_text(prop, "w:fullDate")?,
                format: child_text(prop, "w:dateFormat", "w:val")?,
                lid: child_text(prop, "w:lid", "w:val")?,
                calendar: child_text(prop, "w:calendar", "w:val")?,
                store_as: child_text(prop, "w:storeMappedDataAs", "w:val")?,
            }
        }
        "w:comboBox" | "w:dropDownList" => {
            if prop.attrs.iter().any(|(name, _)| name != "w:lastValue") {
                return None;
            }
            let last_value = attr_text(prop, "w:lastValue")?;
            let mut items = Vec::new();
            for item in prop.elements() {
                if item.name != "w:listItem" || items.len() == MAX_LIST_ITEMS {
                    return None;
                }
                formatting::leaf(item, &["w:displayText", "w:value"])?;
                items.push(ListItem::new(attr_text(item, "w:displayText")?, attr_text(item, "w:value")?));
            }
            if prop.name == "w:comboBox" { ControlKind::ComboBox { items, last_value } } else { ControlKind::DropDown { items, last_value } }
        }
        "w:docPartObj" | "w:docPartList" => {
            children(prop, &[], &["w:docPartGallery", "w:docPartCategory", "w:docPartUnique"])?;
            let gallery = child_text(prop, "w:docPartGallery", "w:val")?;
            ControlKind::Gallery {
                list: prop.name == "w:docPartList",
                gallery,
                category: child_text(prop, "w:docPartCategory", "w:val")?,
                unique: prop.child("w:docPartUnique").map_or(Some(false), formatting::flag)?,
            }
        }
        "w15:repeatingSection" => {
            children(prop, &[], &["w15:sectionTitle", "w15:doNotAllowInsertDeleteSection"])?;
            ControlKind::RepeatingSection {
                title: child_text(prop, "w15:sectionTitle", "w:val")?,
                no_insert_delete: prop.child("w15:doNotAllowInsertDeleteSection").map_or(Some(false), formatting::flag)?,
            }
        }
        "w15:repeatingSectionItem" => {
            formatting::leaf(prop, &[])?;
            ControlKind::RepeatingSectionItem
        }
        "w14:checkbox" => {
            children(prop, &[], &["w14:checked", "w14:checkedState", "w14:uncheckedState"])?;
            let read_glyph = |name, default| {
                let Some(state) = prop.child(name) else { return Some((default, String::new())) };
                formatting::leaf(state, &["w14:val", "w14:font"])?;
                let code = state.attr("w14:val")?;
                if code.len() != 4 {
                    return None;
                }
                let glyph = char::from_u32(u32::from_str_radix(code, 16).ok()?)?;
                (!glyph.is_control()).then_some((glyph, attr_text(state, "w14:font")?))
            };
            let checked = match prop.child("w14:checked") {
                Some(state) => {
                    formatting::leaf(state, &["w14:val"])?;
                    toggle(state.attr("w14:val"))?
                }
                None => false,
            };
            let (checked_char, checked_font) = read_glyph("w14:checkedState", CHECKED)?;
            let (unchecked_char, unchecked_font) = read_glyph("w14:uncheckedState", UNCHECKED)?;
            ControlKind::CheckBox { checked, checked_char, checked_font, unchecked_char, unchecked_font }
        }
        _ => return None,
    })
}

pub(super) fn placeholder(text: &str) -> String {
    text.chars().filter(|ch| *ch != skaf_docs_model::para::OBJ).take(MAX_CONTROL_TEXT).collect()
}

/// Append a row/cell control after resolving the records its content wraps.
pub(super) fn append<T>(
    node: &El,
    output: &mut Vec<T>,
    depth: usize,
    limit: usize,
    read_one: &mut impl FnMut(&El) -> Option<T>,
    wrap: fn(&mut T) -> &mut skaf_docs_model::ControlWrap,
) -> Option<()> {
    if node.name != "w:sdt" {
        if output.len() == limit {
            return None;
        }
        output.push(read_one(node)?);
        return Some(());
    }
    if depth == MAX_DEPTH {
        return None;
    }
    let (control, inner) = read(node, true)?;
    // Row and cell controls own their placeholder through the enclosed
    // paragraphs. Keep the flag on the wrapper and the display text in place.
    let begin = output.len();
    for child in inner.elements() {
        append(child, output, depth + 1, limit, read_one, wrap)?;
    }
    wrap(output.get_mut(begin)?).open.insert(0, control);
    let tail = wrap(output.last_mut()?);
    tail.end_markers.checked_add()?;
    Some(())
}

pub(super) fn wrap_blocks(blocks: &mut skaf_docs_model::Blocks, at: usize, control: ContentControl) -> Option<()> {
    use skaf_docs_model::{Block, InlineObject};
    use std::sync::Arc;
    match Arc::make_mut(blocks.get_mut(at)?) {
        Block::Text(para) => {
            para.insert_object(0, InlineObject::ControlStart { control: Box::new(control) }, &Default::default()).ok()?;
        }
        Block::Grid(table) => table.boundary.edit().open.insert(0, control),
    }
    match Arc::make_mut(blocks.last_mut()?) {
        Block::Text(para) => para.push_object(InlineObject::ControlEnd, &Default::default()),
        Block::Grid(table) => table.boundary.edit().end_markers.checked_add()?,
    }
    Some(())
}
