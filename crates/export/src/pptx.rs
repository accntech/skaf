//! Emit editable slides using the same reading order as Word export.
use crate::{
    Image, MediaQuota, Page, Table,
    as_docx::{hex, image_mime},
    layout::{Item, items},
    zip::Zip,
};
use skaf_docs_xml::{DECL, push_esc};
use std::{
    collections::{BTreeSet, HashMap},
    fmt::Write,
};
mod package;
use package::{NS, Relationships, TREE};

fn emu(points: f64) -> u64 {
    (points.clamp(0., 78740.) * 12700.).round() as u64
}
fn rich(out: &mut String, s: &str, pts: f64, bold: bool, italic: bool, rgb: [f64; 3]) {
    let size = if pts.is_finite() { (pts.clamp(1., 4000.) * 100.).round() as u32 } else { 1200 };
    let _ = write!(out, r#"<a:r><a:rPr sz="{size}" b="{}" i="{}">"#, u8::from(bold), u8::from(italic));
    if let Some(c) = hex(rgb) {
        let _ = write!(out, r#"<a:solidFill><a:srgbClr val="{c}"/></a:solidFill>"#);
    }
    out.push_str("</a:rPr><a:t>");
    push_esc(out, s);
    out.push_str("</a:t></a:r>");
}
fn transform(out: &mut String, prefix: &str, [x, y, w, h]: [f64; 4]) {
    let _ = write!(out, r#"<{prefix}:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></{prefix}:xfrm>"#, emu(x), emu(y), emu(w), emu(h));
}
fn grid(out: &mut String, mut t: Table, width: f64) {
    out.push_str(r#"<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr><a:tableStyleId>{2D5ABB26-0587-4C30-8999-92F81FD0307C}</a:tableStyleId></a:tblPr><a:tblGrid>"#);
    t.cols.push(t.rect[2]);
    let widths = t.cols.windows(2).map(|pair| (pair[1] - pair[0]).clamp(1., 78740.));
    let scale = (width / widths.clone().sum::<f64>()).min(1.);
    for col in widths {
        let _ = write!(out, r#"<a:gridCol w="{}"/>"#, emu(col * scale).max(1));
    }
    out.push_str("</a:tblGrid>");
    for row in t.rows {
        let _ = write!(out, r#"<a:tr h="{}">"#, emu(row_height(&row)));
        for info in row {
            for offset in 0..info.span.max(1) {
                if offset > 0 {
                    out.push_str(r#"<a:tc hMerge="1">"#);
                } else if info.span > 1 {
                    let _ = write!(out, r#"<a:tc gridSpan="{}">"#, info.span);
                } else {
                    out.push_str("<a:tc>");
                }
                out.push_str("<a:txBody><a:bodyPr/><a:p>");
                if offset == 0 {
                    rich(out, &info.text, info.size, info.bold, info.italic, info.color);
                }
                out.push_str("</a:p></a:txBody><a:tcPr>");
                for edge in ["lnL", "lnR", "lnT", "lnB"] {
                    let _ = write!(out, r#"<a:{edge} w="12700"><a:solidFill><a:srgbClr val="999999"/></a:solidFill></a:{edge}>"#);
                }
                out.push_str("</a:tcPr></a:tc>");
            }
        }
        out.push_str("</a:tr>");
    }
    out.push_str("</a:tbl></a:graphicData></a:graphic>");
}
fn row_height(row: &[crate::layout::Cell]) -> f64 {
    row.iter().map(|c| (c.size * 1.6).min(78740.)).fold(20., f64::max)
}
#[derive(Default)]
struct Gallery {
    ids: HashMap<(*const u8, usize, &'static str), usize>,
    quota: MediaQuota,
}
impl Gallery {
    fn put(&mut self, zip: &mut Zip, im: &Image) -> Option<(usize, String)> {
        let key = (im.bytes.as_ptr(), im.bytes.len(), im.ext);
        let next = self.ids.len() + 1;
        let id = self.ids.get(&key).copied().unwrap_or(next);
        if id == next && (image_mime(im.ext) == "application/octet-stream" || !self.quota.accept(im)) {
            return None;
        }
        let name = format!("image{id}.{}", im.ext.to_ascii_lowercase());
        if id == next {
            zip.add(&format!("ppt/media/{name}"), &im.bytes, false);
            self.ids.insert(key, id);
        }
        Some((id, name))
    }
}
fn slide(zip: &mut Zip, index: usize, page: &Page, size: [f64; 2], gallery: &mut Gallery) {
    let mut out = format!("{DECL}<p:sld {NS}><p:cSld>{TREE}");
    let mut rels = Relationships::new();
    rels.add(1, "slideLayout", "../slideLayouts/slideLayout1.xml");
    let mut used = BTreeSet::new();
    let mut id = 2;
    let [w, h] = size;
    let inset = (w * 0.06).min(72.);
    let width = w - inset * 2.;
    let mut y = h / 16.;
    let mut parts: Vec<_> = items(std::slice::from_ref(page)).collect();
    let mut maximum = 0.;
    let mut title = None;
    for (pos, item) in parts.iter().enumerate() {
        if let Item::Para(runs, _) = item {
            let font = runs.iter().filter(|r| !r.text.trim().is_empty()).map(|r| r.block.size).fold(0., f64::max);
            if font > maximum {
                maximum = font;
                title = Some(pos);
            }
        }
    }
    if let Some(pos) = title {
        parts[..=pos].rotate_right(1);
    }
    for (pos, item) in parts.into_iter().enumerate() {
        let height = match item {
            Item::PageBreak => continue,
            Item::Para(line, _) => {
                let is_title = pos == 0 && title.is_some();
                let kind = if is_title { "Title" } else { "TextBox" };
                let height = (1.5 * line.iter().map(|r| r.block.size).fold(12., f64::max)).clamp(if is_title { 36. } else { 18. }, 78740.);
                let _ = write!(out, r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{kind} {id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr>"#);
                transform(&mut out, "a", [inset, y, width, height]);
                out.push_str(r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr/><a:p>"#);
                for run in line {
                    let b = run.block;
                    rich(&mut out, &run.text, b.size, b.bold, b.italic, b.color);
                }
                out.push_str("</a:p></p:txBody></p:sp>");
                height
            }
            Item::Table(t) => {
                let height = t.rows.iter().map(|r| row_height(r)).sum();
                let _ = write!(
                    out,
                    r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{id}" name="Table {id}"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>"#
                );
                transform(&mut out, "p", [inset, y, width, height]);
                grid(&mut out, t, width);
                out.push_str("</p:graphicFrame>");
                height
            }
            Item::Img(im) => {
                let Some((media, name)) = gallery.put(zip, im) else { continue };
                let rid = media + 1;
                if used.insert(media) {
                    rels.add(rid, "image", &format!("../media/{name}"));
                }
                let [l, b, r, t] = im.rect;
                let iw = (r - l).max(1.);
                let ih = (t - b).max(1.);
                let fit = (width / iw).min(h / ih).min(1.);
                let span = (iw * fit).max(1.);
                let height = (ih * fit).max(1.);
                let _ = write!(
                    out,
                    r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="Picture {id}"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId{rid}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>"#
                );
                transform(&mut out, "a", [inset + (width - span) * 0.5, y, span, height]);
                out.push_str(r#"<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#);
                height
            }
        };
        id += 1;
        y = (y + height + 10.).min(78740.);
    }
    out.push_str("</p:spTree></p:cSld></p:sld>");
    zip.add(&format!("ppt/slides/slide{index}.xml"), out.as_bytes(), true);
    rels.save(zip, &format!("ppt/slides/_rels/slide{index}.xml.rels"));
}
pub fn pptx(pages: &[Page], title: &str) -> Vec<u8> {
    let blank = Page { width: 720., height: 540., ..Default::default() };
    let pages = if pages.is_empty() { std::slice::from_ref(&blank) } else { pages };
    let fit = |n: f64, fallback| if n.is_finite() && n > 0. { n.clamp(72., 4032.) } else { fallback };
    let size = [fit(pages[0].width, 720.), fit(pages[0].height, 540.)];
    let mut gallery = Gallery::default();
    let mut zip = Zip::default();
    package::write(&mut zip, pages.len(), size, title);
    for (i, page) in pages.iter().enumerate() {
        slide(&mut zip, i + 1, page, size, &mut gallery);
    }
    zip.finish()
}
#[cfg(test)]
mod tests;
