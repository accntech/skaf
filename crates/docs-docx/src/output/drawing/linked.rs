use super::*;
use crate::linked_chart::{EXT, EXT_REL};
use skaf_docs_model::graphic::GraphicItem;

pub(in crate::output) fn write<'a>(body: &mut Body<'a>, xml: &mut Xml, object: &'a InlineObject, fmt: &CharProps) -> Option<()> {
    let InlineObject::Graphic { graphic, w, h, float, .. } = object else { return None };
    let Some(source) = graphic.source.as_deref() else { return graphic.items.is_empty().then_some(()) };
    let extended = source.refs.first()?.kind == "chartEx";
    let path = body.linked.add(body.document, source, body.charts.len())?;
    let id = body.links.add(if extended { EXT_REL } else { "chart" }, &path, false);
    let direct = if let Some(target) = fmt.link.as_deref() {
        if !skaf_docs_model::link::is_safe_href(target) {
            return None;
        }
        Some(body.links.add("hyperlink", target, true))
    } else {
        None
    };
    xml.open("w:r", &[]);
    if !formatting::character(xml, fmt, true) {
        return None;
    }
    if extended {
        xml.open("mc:AlternateContent", &[("xmlns:mc", MC)]);
        match source.xml() {
            "cx1" => xml.open("mc:Choice", &[("Requires", "cx1"), ("xmlns:cx1", "http://schemas.microsoft.com/office/drawing/2015/9/8/chartex")]),
            "cx" => xml.open("mc:Choice", &[("Requires", "cx"), ("xmlns:cx", EXT)]),
            _ => return None,
        }
    }
    for fallback in [false, true] {
        if fallback {
            if !extended {
                break;
            }
            xml.close();
            xml.open("mc:Fallback", &[]);
        }
        if body.drawings >= 16384 {
            return None;
        }
        body.drawings += 1;
        xml.open("w:drawing", &[]);
        if !frame(xml, float, (*w, *h), object, body.drawings, float.z.checked_sub(1), direct.as_deref()) {
            return None;
        }
        xml.open("a:graphic", &[]);
        let ns = if fallback {
            PICTURE
        } else if extended {
            EXT
        } else {
            "http://schemas.openxmlformats.org/drawingml/2006/chart"
        };
        xml.open("a:graphicData", &[("uri", ns)]);
        if fallback {
            let [GraphicItem::Image { media, .. }] = graphic.items.as_slice() else { return None };
            let rid = super::ink::image_id(body, media)?;
            xml.open("pic:pic", &[]);
            xml.open("pic:nvPicPr", &[]);
            xml.empty("pic:cNvPr", &[("id", "0"), ("name", "Chart preview")]);
            xml.empty("pic:cNvPicPr", &[]);
            xml.close();
            xml.open("pic:blipFill", &[]);
            xml.tag("a:blip").attr("r:embed", rid).empty();
            xml.open("a:stretch", &[]);
            xml.empty("a:fillRect", &[]);
            xml.close();
            xml.close();
            xml.open("pic:spPr", &[]);
            if !transform(xml, float, (0., 0.), (*w, *h), None) {
                return None;
            }
            xml.open("a:prstGeom", &[("prst", "rect")]);
            xml.empty("a:avLst", &[]);
            xml.close();
            xml.close();
            xml.close();
        } else if extended {
            xml.empty("cx:chart", &[("xmlns:cx", EXT), ("r:id", &id)]);
        } else {
            xml.empty("c:chart", &[("xmlns:c", ns), ("r:id", &id)]);
        }
        close_frame(xml, float)?;
    }
    if extended {
        xml.close();
        xml.close();
    }
    xml.close();
    Some(())
}
