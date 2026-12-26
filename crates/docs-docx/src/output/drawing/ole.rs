//! Emit editable previews and rebuild the relationships of retained objects.
use super::*;
use crate::input::parts::ole::{MAX_OBJECTS, MAX_PART, MAX_TOTAL, REL, owned_path};
use skaf_docs_xml::{Doctype, El, Options};

const OFFICE: &str = "urn:schemas-microsoft-com:office:office";

fn metadata(xml: &mut Xml, source: &El, allowed: &[&str]) -> Option<()> {
    if source.elements().next().is_some() || source.attrs.iter().any(|(key, value)| !allowed.contains(&key.as_str()) || value.len() > 8192) {
        return None;
    }
    let tag = source.attrs.iter().fold(xml.tag(&source.name), |tag, (key, value)| tag.attr(key, value));
    tag.empty();
    Some(())
}

pub(super) fn write<'a>(body: &mut Body<'a>, xml: &mut Xml, fmt: &CharProps, object: &'a InlineObject) -> Option<()> {
    let InlineObject::Image { media, w, h, alt, float, crop, fx, ole: Some(source) } = object else { return None };
    if source.xml().len() > 64 << 10 {
        return None;
    }
    let element = Options { doctype: Doctype::Reject, ..Options::default().strict() }.parse(source.xml().as_bytes()).ok()?;
    let is_object = element.name == "w:object";
    if !is_object && element.name != "w:pict" {
        return None;
    }
    let attachment = element.child("o:OLEObject");
    let relationship = match (attachment, source.refs.as_slice()) {
        (None, []) => None,
        (Some(record), [edge])
            if matches!(edge.kind.as_str(), REL | crate::input::parts::ole::PACKAGE)
                && record.attr("r:id").or_else(|| record.attr("id")) == Some(edge.id.as_str()) =>
        {
            let target = if edge.external() {
                if edge.kind != REL
                    || !matches!(edge.target().split_once("://"), Some(("http" | "https", _)))
                    || edge.target().len() > 2048
                    || edge.target().chars().any(char::is_control)
                    || !skaf_docs_model::link::is_safe_href(edge.target())
                {
                    return None;
                }
                edge.target().clone()
            } else {
                if !owned_path(edge.target()) {
                    return None;
                }
                let index = if let Some(&index) = body.oles.get(edge.target().as_str()) {
                    index
                } else {
                    let data = body.document.passthrough.get(edge.target())?;
                    body.ole_bytes = body.ole_bytes.checked_add(data.len())?;
                    if data.len() > MAX_PART as usize || body.ole_bytes > MAX_TOTAL || body.oles.len() >= MAX_OBJECTS {
                        body.split_budget = None;
                        return None;
                    }
                    let index = body.oles.len() + 1;
                    body.oles.insert(edge.target(), index);
                    index
                };
                let (rel, ext, _) = crate::input::parts::ole::descriptor(edge.target())?;
                if edge.kind != rel {
                    return None;
                }
                format!("embeddings/skafObject{index}.{ext}")
            };
            Some((body.links.add(&edge.kind, &target, edge.external()), edge.external()))
        }
        _ => return None,
    };
    let link = body.open_link(xml, fmt)?;
    xml.open("w:r", &[]);
    if !formatting::character(xml, fmt, true) {
        return None;
    }
    xml.tag(&element.name)
        .attr("xmlns:o", OFFICE)
        .attr("xmlns:v", VML)
        .attr_opt("w:dxaOrig", is_object.then(|| element.attr_u32("w:dxaOrig")).flatten())
        .attr_opt("w:dyaOrig", is_object.then(|| element.attr_u32("w:dyaOrig")).flatten())
        .open();
    body.drawings += 1;
    let shape_id = format!("_x0000_i{}", body.drawings + 1024);
    let from_drawingml = element.child("w:drawing").is_some();
    if from_drawingml {
        if !is_object || element.child("v:shape").is_some() {
            return None;
        }
        xml.open("w:drawing", &[]);
        if !frame(xml, float, (*w, *h), object, body.drawings, float.z.checked_sub(1), None) {
            return None;
        }
        xml.open("a:graphic", &[]);
        xml.open("a:graphicData", &[("uri", PICTURE)]);
        if !image(body, xml, object, (0., 0.), false, true) {
            return None;
        }
        close_frame(xml, float)?;
    } else {
        if float.wrap != Wrap::Inline
            || float.hidden
            || !float.rot.is_finite()
            || fx.transparency != 0
            || crop.iter().any(|v| !(0. ..=1.).contains(v))
        {
            return None;
        }
        let template = element.child("v:shape")?;
        let picture = template.child("v:imagedata")?;
        if let Some(definition) = element.child("v:shapetype") {
            if definition.attr("id") != Some("_x0000_t75") {
                return None;
            }
            xml.tag("v:shapetype")
                .attr("id", "_x0000_t75")
                .attr("coordsize", "21600,21600")
                .attr("o:spt", 75)
                .attr("filled", "f")
                .attr("stroked", "f")
                .open();
            xml.empty("v:path", &[("o:connecttype", "rect")]);
            xml.close();
        }
        let mut style = format!("width:{w}pt;height:{h}pt");
        use std::fmt::Write as _;
        if float.rot != 0. {
            write!(style, ";rotation:{}", float.rot).ok()?;
        }
        if float.flip_h || float.flip_v {
            style.push_str(match (float.flip_h, float.flip_v) {
                (true, true) => ";flip:x y",
                (true, false) => ";flip:x",
                _ => ";flip:y",
            });
        }
        xml.tag("v:shape")
            .attr("id", &shape_id)
            .attr("type", "#_x0000_t75")
            .attr("style", style)
            .attr_opt("alt", (!alt.is_empty()).then_some(alt))
            .attr_opt("o:ole", is_object.then_some(""))
            .open();
        let id = ink::image_id(body, media)?;
        let attribute = if picture.attr("id").is_some() && picture.attr("r:id").is_none() { "id" } else { "r:id" };
        let mut preview = xml.tag("v:imagedata").attr(attribute, id);
        let (gain, black) = fx.to_vml();
        if fx.changes_pixels() {
            preview = preview.attr("gain", gain).attr("blacklevel", black);
        }
        for (key, value) in ["cropleft", "croptop", "cropright", "cropbottom"].into_iter().zip(crop) {
            if *value != 0. {
                preview = preview.attr(key, value);
            }
        }
        preview.empty();
        if let Some(lock) = template.child("o:lock") {
            metadata(xml, lock, &["v:ext", "ungrouping", "rotation", "cropping", "verticies", "vertices", "text", "grouping", "aspectratio"])?;
        }
        if let Some(signature) = template.child("o:signatureline") {
            metadata(
                xml,
                signature,
                &[
                    "v:ext",
                    "id",
                    "provid",
                    "issignatureline",
                    "allowcomments",
                    "showsigndate",
                    "o:suggestedsigner",
                    "o:suggestedsigner2",
                    "o:suggestedsigneremail",
                    "o:signinginstructions",
                    "o:addlxml",
                    "o:sigprovurl",
                ],
            )?;
        } else if !is_object {
            return None;
        }
        xml.close();
    }
    if let (Some(record), Some((id, external))) = (attachment, relationship) {
        let program =
            record.attr("ProgID").filter(|v| v.len() <= 256 && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')))?;
        let aspect = match record.attr("DrawAspect").unwrap_or("Content") {
            "Content" => "Content",
            "Icon" => "Icon",
            _ => return None,
        };
        if !crate::input::parts::ole::field_codes(record) {
            return None;
        }
        let tag = xml
            .tag("o:OLEObject")
            .attr("Type", if external { "Link" } else { "Embed" })
            .attr("ProgID", program)
            .attr_opt("ShapeID", (!from_drawingml).then_some(&shape_id))
            .attr("DrawAspect", aspect)
            .attr("ObjectID", format_args!("_{}", 1_000_000_000 + body.drawings))
            .attr_opt("UpdateMode", external.then_some("OnCall"))
            .attr(if record.attr("r:id").is_some() { "r:id" } else { "id" }, id);
        if record.child("o:FieldCodes").is_some() {
            tag.open();
            xml.tag("o:FieldCodes").text(r"\s");
            xml.close();
        } else {
            tag.empty();
        }
    }
    xml.close();
    xml.close();
    if link {
        xml.close();
    }
    Some(())
}
