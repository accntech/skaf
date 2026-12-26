use super::*;
use skaf_docs_model::graphic::GraphicItem;

const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
pub(super) fn write<'a>(body: &mut Body<'a>, xml: &mut Xml, object: &'a InlineObject, fmt: Option<&CharProps>, member: Option<Pair>) -> Option<()> {
    let InlineObject::Graphic { graphic, w, h, float, .. } = object else { return None };
    let source = graphic.source.as_deref()?;
    let [edge] = source.refs.as_slice() else { return None };
    if member.is_none() && edge.kind == "member" {
        return Some(());
    }
    if edge.external() || !crate::ink::key(edge.target()) || source.xml().len() > 1 << 20 || body.inks.len() >= MAX_PARTS {
        return None;
    }
    let data = body.document.passthrough.get(edge.target())?;
    body.ink_bytes = body.ink_bytes.checked_add(data.len() + source.xml().len())?;
    if body.ink_bytes > 64 << 20 {
        body.split_budget = None;
        return None;
    }
    let template = skaf_docs_xml::Options { doctype: skaf_docs_xml::Doctype::Reject, ..skaf_docs_xml::Options::default().strict() }
        .parse(source.xml().as_bytes())
        .ok()?;
    let is_direct = template.name == "w:contentPart";
    if !is_direct && template.name != "w14:contentPart" {
        return None;
    }
    body.inks.push(data);
    let id = body.links.add("customXml", &format!("ink/ink{}.xml", body.inks.len()), false);
    if let Some(props) = fmt {
        if props.link.is_some() {
            return None;
        }
        xml.open("w:r", &[]);
        if !formatting::character(xml, props, true) {
            return None;
        }
        if is_direct {
            xml.tag("w:contentPart").attr("r:id", id).empty();
            xml.close();
            return Some(());
        }
    }
    let image = graphic.items.iter().find_map(|item| if let GraphicItem::Image { media, .. } = item { Some(media.as_str()) } else { None });
    if image.is_some() {
        xml.open("mc:AlternateContent", &[]);
        xml.open("mc:Choice", &[("xmlns:wpi", crate::ink::NAMESPACE), ("Requires", "wpi")]);
    }
    if member.is_none() {
        xml.open("w:drawing", &[]);
        if !frame(xml, float, (*w, *h), object, body.drawings + 1, float.z.checked_sub(1), None) {
            return None;
        }
        body.drawings += 1;
        xml.open("a:graphic", &[]);
        xml.open("a:graphicData", &[("uri", crate::ink::NAMESPACE)]);
    }
    xml.tag("w14:contentPart").attr("xmlns:w14", W14).attr("r:id", id).attr_opt("bwMode", template.attr("bwMode")).open();
    if let Some(meta) = template.child("w14:nvContentPartPr").and_then(|n| n.child("w14:cNvPr")) {
        xml.open("w14:nvContentPartPr", &[]);
        xml.tag("w14:cNvPr").attr("id", meta.attr_u32("id")?).attr("name", meta.attr("name")?).empty();
        xml.empty("w14:cNvContentPartPr", &[]);
        xml.close();
    }
    xml.tag("w14:xfrm")
        .attr_opt("rot", (float.rot != 0.).then_some((float.rot * 60000.).round() as i32))
        .attr_opt("flipH", float.flip_h.then_some(1))
        .attr_opt("flipV", float.flip_v.then_some(1))
        .open();
    if member.is_none()
        && (*w, *h) == (graphic.w, graphic.h)
        && let Some(tr) = template.child("w14:xfrm")
        && let (Some(off), Some(ext)) = (tr.child("a:off"), tr.child("a:ext"))
    {
        xml.tag("a:off").attr("x", off.attr("x")?.parse::<i64>().ok()?).attr("y", off.attr("y")?.parse::<i64>().ok()?).empty();
        xml.tag("a:ext").attr("cx", ext.attr("cx")?.parse::<u64>().ok()?).attr("cy", ext.attr("cy")?.parse::<u64>().ok()?).empty();
    } else {
        point(xml, "a:off", member.unwrap_or_default());
        extent(xml, "a:ext", (*w, *h));
    }
    xml.close();
    xml.close();
    if member.is_none() {
        close_frame(xml, float)?;
    }
    if let Some(media) = image {
        let rid = image_id(body, media)?;
        xml.close();
        xml.open("mc:Fallback", &[]);
        if let Some(at) = member {
            xml.open("pic:pic", &[]);
            xml.open("pic:nvPicPr", &[]);
            xml.empty("pic:cNvPr", &[("id", "0"), ("name", "Ink preview")]);
            xml.empty("pic:cNvPicPr", &[]);
            xml.close();
            xml.open("pic:blipFill", &[]);
            xml.tag("a:blip").attr("r:embed", rid).empty();
            xml.close();
            xml.open("pic:spPr", &[]);
            if !transform(xml, float, at, (*w, *h), None) {
                return None;
            }
            xml.open("a:prstGeom", &[("prst", "rect")]);
            xml.empty("a:avLst", &[]);
            xml.close();
            xml.close();
            xml.close();
        } else {
            xml.open("w:pict", &[("xmlns:v", VML)]);
            xml.tag("v:shape").attr("style", format_args!("width:{w}pt;height:{h}pt")).open();
            xml.tag("v:imagedata").attr("r:id", rid).empty();
            xml.close();
            xml.close();
        }
        xml.close();
        xml.close();
    }
    if fmt.is_some() {
        xml.close();
    }
    Some(())
}

pub(in crate::output) fn image_id<'a>(body: &mut Body<'a>, media: &'a str) -> Option<String> {
    if media.len() > 120 || media.starts_with('.') || !media.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')) {
        return None;
    }
    body.document.media.get(media)?;
    if !body.images.contains_key(media) && !body.image_paths.insert(media.to_ascii_lowercase()) {
        return None;
    }
    let path = body.images.entry(media).or_insert_with(|| format!("media/{media}"));
    let rid = body.links.add("image", path, false);
    Some(rid)
}
