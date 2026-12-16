use baya_pdf_engine::{
    Edit, LinkAction, LinkHighlight, LinkStyle, LinkZoom, read_remote_document, remote_document_path_is_absolute, resolve_remote_document_path,
};
use baya_pdf_render::{DestView, LinkTarget, RemoteDestination};
use serde_json::{Value, json};
use std::path::Path;

use crate::comments::parse_color;
use crate::{Args, Automation, Result, failed};

use super::printing::bad;
use crate::comments::rect_to_user;
use baya_pdf_engine::Document;
use std::collections::{HashMap, HashSet};

pub(crate) fn destination_report(doc: &Document, destination: RemoteDestination) -> (bool, Value, Option<&'static str>) {
    let mut detail = json!({"kind":"page"});
    let (page, view) = match destination {
        RemoteDestination::Default => return (true, json!({"kind":"default"}), None),
        RemoteDestination::Named(key) => {
            detail = json!({"kind":"named","name":key});
            let Some(pos) = baya_pdf_render::named_destination(doc.bytes.clone(), doc.password.as_deref(), &key) else {
                return (false, detail, Some("The PDF opened, but the named destination was not applied."));
            };
            pos
        }
        RemoteDestination::Page { page, view } => (page, view),
    };
    detail["page"] = json!(page.saturating_add(1));
    use DestView::*;
    detail["view"] = match view {
        Xyz { left, top, zoom } => json!({"left":left,"top":top,"zoom":zoom,"kind":"xyz"}),
        FitR { rect } => json!({"rect":rect,"kind":"fit_r"}),
        FitH { top } => json!({"top":top,"kind":"fit_h"}),
        FitV { left } => json!({"left":left,"kind":"fit_v"}),
        Fit => json!({"kind":"fit"}),
        Top => json!({"kind":"top"}),
    };
    let ok = page < doc.info.pages.len();
    (ok, detail, (!ok).then_some("The PDF opened, but the page destination is out of range."))
}
const ZOOMS: [(&str, LinkZoom); 5] = [
    ("fit_width", LinkZoom::FitWidth),
    ("fit_height", LinkZoom::FitHeight),
    ("fit_visible", LinkZoom::FitVisible),
    ("fit_page", LinkZoom::FitPage),
    ("inherit", LinkZoom::Inherit),
];
fn zoom_value(value: LinkZoom) -> Value {
    if let LinkZoom::Percent(percent) = value {
        return json!(percent);
    }
    json!(ZOOMS.iter().find(|(_, mode)| *mode == value).map(|item| item.0))
}
fn zoom_arg(v: &Value) -> Result<LinkZoom> {
    if let Some(name) = v.as_str() {
        if name == "actual" {
            return Ok(LinkZoom::Percent(100.));
        }
        return ZOOMS.iter().find_map(|&(label, z)| (label == name).then_some(z)).ok_or_else(|| bad(format!("unknown zoom {name:?}")));
    }
    let percent = v.as_f64().ok_or_else(|| bad("zoom is a name or a percentage"))?;
    if !percent.is_finite() || percent <= 0. {
        return Err(bad("zoom must be a positive percentage"));
    }
    Ok(LinkZoom::Percent(percent.clamp(1., 6400.)))
}
fn action(a: &Args, count: usize, base: Option<&LinkAction>) -> Result<Option<LinkAction>> {
    let target = a.opt_int("to_page")?;
    let zoom = a.get("zoom").map(zoom_arg).transpose()?;
    if let Some(url) = a.opt_str("url")? {
        if target.is_some() {
            return Err(bad("pass url or to_page, not both"));
        }
        if zoom.is_some() {
            return Err(bad("zoom goes with to_page, not url"));
        }
        return Ok(Some(LinkAction::Uri(url.into())));
    }
    if target.is_none() && zoom.is_none() {
        return Ok(None);
    }
    let (original, default) = if let Some(LinkAction::Page { page, zoom }) = base { (Some(*page), *zoom) } else { (None, LinkZoom::FitPage) };
    let page = if let Some(n) = target {
        usize::try_from(n).ok().and_then(|n| n.checked_sub(1)).filter(|i| *i < count).ok_or_else(|| bad(format!("to_page must be 1–{count}")))?
    } else {
        original.ok_or_else(|| bad("zoom needs to_page: the link doesn't go to a page"))?
    };
    Ok(Some(LinkAction::Page { page, zoom: zoom.unwrap_or(default) }))
}
fn style(a: &Args, base: LinkStyle) -> Result<LinkStyle> {
    let highlight = match a.opt_str("highlight")? {
        None => base.highlight,
        Some("invert") => LinkHighlight::Invert,
        Some("none") => LinkHighlight::None,
        Some("inset") => LinkHighlight::Inset,
        Some("outline") => LinkHighlight::Outline,
        Some(k) => return Err(bad(format!("unknown highlight {k:?}"))),
    };
    Ok(LinkStyle {
        highlight,
        visible: a.opt_bool("visible")?.unwrap_or(base.visible),
        width: a.opt_num("width")?.map_or(base.width, |n| n.clamp(1., 3.)),
        color: a.opt_str("color")?.map(parse_color).transpose()?.unwrap_or(base.color),
        ..base
    })
}
fn show_target(row: &mut Value, doc: &Document, action: &LinkAction, to: Option<&LinkTarget>) {
    if let LinkAction::Uri(raw) = action {
        row["url"] = json!(raw);
        match to {
            Some(LinkTarget::Uri(url)) if url != raw => row["resolved_url"] = json!(url),
            None => {
                if let Some(url) = baya_pdf_render::resolve_uri(doc.info.uri_base.as_deref(), raw)
                    && url != *raw
                {
                    row["resolved_url"] = Value::String(url)
                }
            }
            _ => {}
        }
        return;
    }
    if let Some(LinkTarget::Page(index, view)) = to {
        row["to_page"] = json!(index.saturating_add(1));
        if let Some(dest) = doc.info.pages.get(*index).and_then(|p| crate::destination(view, p)) {
            row["destination"] = dest
        }
        if let LinkAction::Page { zoom, .. } = action { row["zoom"] = zoom_value(*zoom) } else { row["named"] = Value::Bool(true) }
    } else if let LinkAction::Page { page, zoom } = action {
        row["to_page"] = json!(page.saturating_add(1));
        row["zoom"] = zoom_value(*zoom)
    } else if let LinkAction::Other(tag) = action {
        row["other"] = json!(tag)
    }
}
fn bounds(q: &[f32; 8]) -> [f32; 4] {
    let mut area = [q[0], q[1], q[0], q[1]];
    for p in q[2..].as_chunks::<2>().0 {
        for i in 0..2 {
            area[i] = area[i].min(p[i]);
            area[i + 2] = area[i + 2].max(p[i])
        }
    }
    area
}
fn link_pos(a: &Args, key: &str) -> Result<usize> {
    let value = a.int(key)?;
    if value < 1 {
        return Err(bad(format!("{key} must be 1 or more")));
    }
    usize::try_from(value - 1).map_err(|_| bad(format!("{key} is out of range")))
}
impl Automation {
    pub(crate) fn link_list(&self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let page_map: HashMap<_, _> = doc.info.links.iter().map(|l| ((l.page, l.index), l)).collect();
        let mut rows = Vec::with_capacity(doc.links().len());
        for link in doc.links() {
            let view = |area| crate::view_rect(&doc.info, link.page, area);
            let mut row = json!({"index":link.index+1,"page":link.page+1,"visible":link.style.visible,"rect":view(link.rect.map(|n|n as f32))});
            let info = page_map.get(&(link.page, link.index));
            if let Some(item) = info
                && !item.quads.is_empty()
            {
                row["active_areas"] = Value::Array(item.quads.iter().map(|quad| json!(view(bounds(quad)))).collect());
            }
            show_target(&mut row, doc, &link.action, info.map(|l| &l.target));
            rows.push(row)
        }
        let mut out = json!({"count":rows.len()});
        out["links"] = Value::Array(rows);
        if a.opt_bool("text_links")? == Some(true) {
            let total = doc.info.pages.len().max(1);
            let first = usize::try_from(a.opt_int("text_links_from")?.unwrap_or(1))
                .ok()
                .filter(|&n| (1..=total).contains(&n))
                .ok_or_else(|| bad(format!("text_links_from must be a page from 1 to {total}")))?;
            let page = self.session.text_links(doc.id, first - 1);
            if let Some(next) = page.next_page {
                out["text_links_next_page"] = json!(next.saturating_add(1))
            }
            let mut detected = Vec::with_capacity(page.links.len());
            for (i, hit) in page.links {
                let mut row = json!({"url":hit.uri,"rects":hit.rects,"page":i+1});
                if let Err(e) = baya_pdf_engine::links::document_url(&hit.uri) {
                    row["blocked"] = Value::String(e.to_string())
                }
                detected.push(row)
            }
            out["text_links"] = Value::Array(detected);
        }
        Ok(out)
    }

    pub(crate) fn link_open(&mut self, a: &Args) -> Result<Value> {
        let doc = self.doc(a)?;
        let page = link_pos(a, "page")?;
        let index = link_pos(a, "index")?;
        if page >= doc.info.pages.len() {
            return Err(bad(format!("page {} is out of range: the document has {} pages", page + 1, doc.info.pages.len())));
        }
        let link = doc
            .info
            .links
            .iter()
            .find(|item| (item.page, item.index) == (page, index))
            .ok_or_else(|| failed(format!("page {} has no link {} (see link_list)", page + 1, index + 1)))?;
        let mut out = json!({});
        let (bytes, name, path, dest, window) = match &link.target {
            LinkTarget::RemoteGoTo { file, destination, new_window, .. } => {
                let location = resolve_remote_document_path(doc.path.as_deref().map(Path::new), file).map_err(failed)?;
                if remote_document_path_is_absolute(file) && a.opt_bool("allow_absolute")? != Some(true) {
                    return Err(failed(
                        "this GoToR link names an absolute local path; review the target with link_list and pass allow_absolute: true to open it",
                    ));
                }
                let resolved = self.resolve(location.to_str().ok_or_else(|| failed("linked path is not valid UTF-8"))?, false)?;
                let payload = read_remote_document(&resolved).map_err(|e| failed(format!("{}: {e}", resolved.display())))?;
                let shown = self.root.as_ref().and_then(|root| resolved.strip_prefix(root).ok()).unwrap_or(&resolved);
                out["path"] = json!(shown.to_string_lossy());
                let label = resolved.file_name().unwrap_or_default().to_string_lossy().into_owned();
                (payload, label, Some(resolved.to_string_lossy().into_owned()), destination.clone(), *new_window)
            }
            LinkTarget::EmbeddedGoTo { source, destination, new_window } => {
                let file = doc
                    .info
                    .attachments
                    .iter()
                    .find(|f| &f.source == source)
                    .ok_or_else(|| failed("the file this GoToE link names is not attached to the document"))?;
                let data = baya_pdf_render::attachment_data(&doc.bytes, doc.password.as_deref(), file).map_err(failed)?;
                if !baya_pdf_render::looks_like_pdf(&data) {
                    return Err(failed(format!("{} is not a PDF, so the GoToE link can't open it", file.name)));
                }
                out["embedded_file"] = json!(file.name);
                (data, file.name.clone(), None, destination.clone(), *new_window)
            }
            _ => return Err(bad("the selected link is not a supported local PDF GoToR or embedded GoToE link")),
        };
        let id = self.session.open(name, path, bytes.into(), a.opt_str("password")?).map_err(failed)?;
        let target = self.session.get(id).ok_or_else(|| failed("the linked document vanished"))?;
        let (applied, detail, warning) = destination_report(target, dest);
        out["destination"] = detail;
        out["destination_applied"] = Value::Bool(applied);
        out["document"] = crate::summary(target);
        out["warning"] = json!(warning);
        out["new_window_hint"] = json!(window);
        Ok(out)
    }
    pub(crate) fn link_add(&mut self, a: &Args) -> Result<Value> {
        self.write_link(a, false)
    }
    pub(crate) fn link_edit(&mut self, a: &Args) -> Result<Value> {
        self.write_link(a, true)
    }
    pub(crate) fn link_delete(&mut self, a: &Args) -> Result<Value> {
        let (page, index, _, _) = self.lookup_link(a)?;
        let edit = Edit::DeleteLink { page, index };
        self.apply(a, edit)
    }
    fn lookup_link(&self, a: &Args) -> Result<(usize, usize, LinkStyle, &LinkAction)> {
        let number = a.int("index")?;
        let page = self.page(a)?;
        let found = usize::try_from(number).ok().and_then(|n| n.checked_sub(1));
        let links = self.doc(a)?.links();
        let entry = links
            .iter()
            .find(|l| l.page == page && Some(l.index) == found)
            .ok_or_else(|| failed(format!("page {} has no link {number} (see link_list)", page + 1)))?;
        Ok((page, entry.index, entry.style, &entry.action))
    }
    fn write_link(&mut self, a: &Args, existing: bool) -> Result<Value> {
        let (page, slot, old, prior) = if existing {
            let (page, i, s, t) = self.lookup_link(a)?;
            (page, Some(i), s, Some(t))
        } else {
            (self.page(a)?, None, LinkStyle::default(), None)
        };
        let doc = self.doc(a)?;
        let rect = a.nums("rect").map_err(|_| bad("rect must be 4 numbers"))?.map(|r| rect_to_user(&doc.info.pages[page], r));
        let target = action(a, doc.info.pages.len(), prior)?;
        let next = style(a, old)?;
        let edit = match slot {
            Some(index) => Edit::SetLink { page, index, rect, action: target, style: (old != next).then_some(next) },
            None => Edit::AddLink {
                page,
                rect: rect.ok_or_else(|| bad("link_add needs rect"))?,
                style: next,
                action: target.ok_or_else(|| bad("pass url or to_page"))?,
            },
        };
        self.apply(a, edit)
    }
    pub(crate) fn links_from_urls(&mut self, a: &Args) -> Result<Value> {
        let links = self.session.find_urls(self.doc(a)?.id);
        if links.is_empty() {
            return Err(failed("no unlinked web addresses were found in the text"));
        }
        let created = Value::Array(links.iter().map(|item| json!(item.2)).collect());
        let mut out = self.apply(a, Edit::AddLinks { style: Default::default(), links })?;
        out["created"] = created;
        Ok(out)
    }
    pub(crate) fn links_remove(&mut self, a: &Args) -> Result<Value> {
        let pages = a.get("pages").map(|_| self.pages(a, "pages")).transpose()?;
        let links = self.doc(a)?.links();
        let total = if let Some(ids) = &pages {
            let selected: HashSet<_> = ids.iter().copied().collect();
            links.iter().filter(|item| selected.contains(&item.page)).count()
        } else {
            links.len()
        };
        let mut result = self.apply(a, Edit::RemoveLinks { pages })?;
        result["removed"] = json!(total);
        Ok(result)
    }
}
