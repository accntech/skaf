use super::{
    Document, Value, comments,
    error::{Result, ToolError},
    json,
};
use baya_pdf_render::{AttachmentSource, DocInfo, PageInfo};
use std::collections::{BTreeSet, HashMap};
const MAX_STYLE_LEVELS: usize = 9;
const MAX_BOOKMARK_POSITION: f64 = 1_000_000.;
pub(crate) struct Args<'a>(pub(crate) &'a Value);
fn invalid(reason: impl Into<String>) -> ToolError {
    ToolError::InvalidArgs(reason.into())
}
fn zero(n: i64) -> Option<usize> {
    usize::try_from(n).ok()?.checked_sub(1)
}
impl<'v> Args<'v> {
    pub(crate) fn get(&self, k: &str) -> Option<&'v Value> {
        match self.0.get(k)? {
            Value::Null => None,
            v => Some(v),
        }
    }
    pub(crate) fn missing(k: &str) -> ToolError {
        invalid(format!("missing argument {k}"))
    }
    pub(crate) fn wrong(k: &str, t: &str) -> ToolError {
        invalid(format!("{k} must be {t}"))
    }
    fn required(&self, k: &str) -> Result<&'v Value> {
        self.get(k).ok_or_else(|| Self::missing(k))
    }
    fn optional<T>(&self, k: &str, desc: &str, read: impl FnOnce(&'v Value) -> Option<T>) -> Result<Option<T>> {
        match self.get(k) {
            None => Ok(None),
            Some(v) => read(v).map(Some).ok_or_else(|| Self::wrong(k, desc)),
        }
    }
    pub(crate) fn str(&self, k: &str) -> Result<&'v str> {
        self.required(k)?.as_str().ok_or_else(|| Self::wrong(k, "a string"))
    }
    pub(crate) fn int(&self, k: &str) -> Result<i64> {
        self.required(k)?.as_i64().ok_or_else(|| Self::wrong(k, "an integer"))
    }
    pub(crate) fn opt_int(&self, k: &str) -> Result<Option<i64>> {
        self.optional(k, "an integer", Value::as_i64)
    }
    pub(crate) fn opt_str(&self, k: &str) -> Result<Option<&'v str>> {
        self.optional(k, "a string", Value::as_str)
    }
    pub(crate) fn opt_bool(&self, k: &str) -> Result<Option<bool>> {
        self.optional(k, "true or false", Value::as_bool)
    }
    pub(crate) fn opt_num(&self, k: &str) -> Result<Option<f64>> {
        self.optional(k, "a number", |v| v.as_f64().filter(|n| n.is_finite()))
    }
    fn list<T>(&self, k: &str, desc: &str, decode: impl Fn(&'v Value) -> Option<T>) -> Result<Vec<T>> {
        let bad = || Self::wrong(k, desc);
        self.required(k)?.as_array().ok_or_else(bad)?.iter().map(|v| decode(v).ok_or_else(bad)).collect()
    }
    pub(crate) fn strs(&self, k: &str) -> Result<Vec<&'v str>> {
        self.list(k, "an array of strings", Value::as_str)
    }
    pub(crate) fn ints(&self, k: &str) -> Result<Vec<i64>> {
        self.list(k, "an array of integers", Value::as_i64)
    }
    pub(crate) fn opt_ints(&self, k: &str) -> Result<Option<Vec<i64>>> {
        self.get(k).map(|_| self.ints(k)).transpose()
    }
    pub(crate) fn path(&self, k: &str) -> Result<Vec<usize>> {
        match self.opt_path(k)? {
            None => Err(Self::missing(k)),
            Some(path) if path.is_empty() => Err(invalid(format!("{k} must not be empty"))),
            Some(path) => Ok(path),
        }
    }
    pub(crate) fn opt_path(&self, k: &str) -> Result<Option<Vec<usize>>> {
        let Some(v) = self.get(k) else { return Ok(None) };
        let bad = || Self::wrong(k, "an array of integers");
        let indices = v
            .as_array()
            .ok_or_else(bad)?
            .iter()
            .map(|n| zero(n.as_i64().ok_or_else(bad)?).ok_or_else(|| Self::wrong(k, "1-based positions")))
            .collect::<Result<_>>()?;
        Ok(Some(indices))
    }
    pub(crate) fn bookmark_coordinate(&self, k: &str) -> Result<Option<f32>> {
        self.opt_num(k)?
            .map(|x| {
                if x.abs() > MAX_BOOKMARK_POSITION {
                    Err(invalid(format!("{k} must be between -{MAX_BOOKMARK_POSITION} and {MAX_BOOKMARK_POSITION} points")))
                } else {
                    Ok(x as f32)
                }
            })
            .transpose()
    }
}
pub(crate) fn one_based(values: &[i64]) -> Result<Vec<usize>> {
    values.iter().map(|&n| zero(n).ok_or_else(|| invalid(format!("page numbers start at 1 (got {n})")))).collect()
}
pub(crate) fn text_style_levels(a: &Args) -> Result<Vec<baya_pdf_engine::text_style_bookmarks::TextStyle>> {
    let list = a.0["levels"].as_array().ok_or_else(|| invalid("levels must list a style for each bookmark level"))?;
    if !(1..=MAX_STYLE_LEVELS).contains(&list.len()) {
        return Err(invalid(format!("levels must list 1 to {MAX_STYLE_LEVELS} styles")));
    }
    let mut out = Vec::with_capacity(list.len());
    for (i, v) in list.iter().enumerate() {
        let bad = |what: &str| invalid(format!("levels[{i}]: {what}"));
        let Some(font) = v["font"].as_str().filter(|s| !s.is_empty()) else { return Err(bad("font must be a font name from text_styles")) };
        let Some(size) = v["size"].as_f64().filter(|&n| n > 0. && n.is_finite()) else { return Err(bad("size must be a positive number")) };
        let flag = |k| Args(v).opt_bool(k).map(|v| v.unwrap_or_default()).map_err(|_| bad(&format!("{k} must be true or false")));
        out.push(baya_pdf_engine::text_style_bookmarks::TextStyle { font: font.to_owned(), size, bold: flag("bold")?, italic: flag("italic")? })
    }
    Ok(out)
}
pub(crate) fn parse_style_ranges(input: Option<&Value>) -> Result<Vec<baya_pdf_engine::RangeStyle>> {
    use baya_pdf_engine::{FontFamily, RangeStyle};
    let Some(value) = input else { return Ok(vec![]) };
    let Some(rows) = value.as_array().filter(|rows| rows.len() <= 1024) else {
        return Err(Args::wrong("ranges", "an array of at most 1024 style objects"));
    };
    let mut out = Vec::with_capacity(rows.len());
    for v in rows {
        let a = Args(v);
        let [left, right] = v["range"].as_array().map(Vec::as_slice).unwrap_or_default() else {
            return Err(Args::wrong("range", "[start,end] UTF-8 byte offsets"));
        };
        let offset = |v: &Value| v.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| Args::wrong("range", "nonnegative byte offsets"));
        let range = offset(left)?..offset(right)?;
        let family = if let Some(name) = a.opt_str("font")? {
            let face = match name {
                "times" => FontFamily::Times,
                "courier" => FontFamily::Courier,
                "helvetica" => FontFamily::Helvetica,
                _ => return Err(Args::wrong("font", "helvetica, times or courier")),
            };
            Some((face, a.opt_bool("bold")? == Some(true), a.opt_bool("italic")? == Some(true)))
        } else {
            None
        };
        let resource = a.opt_str("font_resource")?.map(String::from);
        let size = a.opt_num("size")?;
        let color = a.opt_str("color")?.map(comments::parse_color).transpose()?;
        let underline = a.opt_bool("underline")?;
        let char_spacing = a.opt_num("char_spacing")?;
        let scale = a.opt_num("scale")?;
        out.push(RangeStyle { range, family, resource, size, color, underline, char_spacing, scale })
    }
    Ok(out)
}
fn attachment_key(source: &AttachmentSource) -> Option<&str> {
    if let AttachmentSource::Document { key } = source { Some(key) } else { None }
}
pub(crate) fn document_attachment_keys(doc: &Document) -> Vec<String> {
    doc.info.attachments.iter().filter_map(|f| attachment_key(&f.source).map(str::to_owned)).collect()
}
fn page1(n: usize) -> usize {
    n.saturating_add(1)
}
pub(crate) fn destination(view: &baya_pdf_render::DestView, p: &PageInfo) -> Option<Value> {
    use baya_pdf_render::DestView::*;
    let (kind, left, top) = match view {
        Top => return None,
        Fit => return Some(json!({"fit":"Fit"})),
        FitR { rect } => return Some(json!({"fit":"FitR","rect":comments::rect_to_view(p,*rect)})),
        FitH { top } => ("FitH", None, *top),
        FitV { left } => ("FitV", *left, None),
        Xyz { left, top, .. } => ("XYZ", *left, *top),
    };
    let [x, y] = p.dest_fraction(left, top, 0);
    let number = |n: f32| f64::from((n * 100.).round() / 100.);
    let mut result = json!({"fit":kind,"left":x.map(|v|number(v*p.width)),"top":y.map(|v|number(v*p.height))});
    if let Xyz { zoom, .. } = view {
        result["zoom"] = json!(zoom.map(f64::from))
    }
    Some(result)
}
/// Build child arrays from the end of the preorder list, avoiding recursive JSON construction.
pub(crate) fn nest_rows(rows: &[baya_pdf_engine::BookmarkRow], pages: &[PageInfo]) -> Vec<Value> {
    let mut stack: Vec<(usize, Value)> = vec![];
    for row in rows.iter().rev() {
        let level = row.path.len().max(1);
        let mut children = Vec::new();
        while stack.last().is_some_and(|x| x.0 > level) {
            if let Some((_, v)) = stack.pop() {
                children.push(v)
            }
        }
        let path: Value = row.path.iter().map(|&x| Value::from(page1(x))).collect();
        let mut item = json!({"page":row.page.map(page1),"open":row.open,"title":row.title});
        item["path"] = path;
        item["children"] = Value::Array(children);
        for (key, on) in [("bold", row.bold), ("italic", row.italic)] {
            if on {
                item[key] = Value::Bool(true)
            }
        }
        if let Some(color) = row.color {
            item["color"] = json!(color)
        }
        if let Some(dest) = row.page.and_then(|n| pages.get(n)).and_then(|p| destination(&row.view, p)) {
            item["destination"] = dest
        }
        stack.push((level, item))
    }
    stack.into_iter().rev().map(|v| v.1).collect()
}

fn permissions(d: &Document, include_owner: bool) -> Value {
    let Some(s) = d.security_summary() else { return json!({"protected":false}) };
    let p = s.permissions;
    let printing = match (p.print(), p.print_high_quality()) {
        (false, _) => "none",
        (true, false) => "low",
        _ => "high",
    };
    let mut value = json!({"method":s.method,"pending":s.pending,"protected":true,"printing":printing,
 "copy":p.copy(),"annotate":p.annotate(),"accessibility":p.extract_for_accessibility(),
 "fill_forms":p.fill_forms(),"modify":p.modify(),"extract_pages":p.extract_pages(),"assemble":p.assemble()});
    if include_owner {
        value["opened_as_owner"] = Value::Bool(s.owner)
    }
    value
}
pub(crate) fn security(d: &Document) -> Value {
    permissions(d, false)
}
pub(crate) fn summary(d: &Document) -> Value {
    let editable = d.read_only_reason.is_none();
    json!({"doc":d.id.0,"name":d.name,"path":d.path,"dirty":d.dirty,"editable":editable,"read_only_reason":d.read_only_reason,
 "undo":d.can_undo(),"redo":d.can_redo(),"pages":d.info.pages.len(),"encrypted":d.info.encrypted})
}
pub fn view_rect(info: &DocInfo, page: usize, rect: [f32; 4]) -> [f32; 4] {
    match info.pages.get(page) {
        None => rect,
        Some(p) => comments::rect_to_view(p, rect),
    }
}
fn pages(d: &Document, selected: &BTreeSet<usize>) -> Value {
    let boxes = (!selected.is_empty()).then(|| d.page_boxes());
    d.info
        .pages
        .iter()
        .enumerate()
        .map(|(n, p)| {
            let mut out = json!({"label":p.label,"page":page1(n),"rotation":p.rotation,"width":p.width,"height":p.height});
            if selected.contains(&n) {
                out["boxes"] = Value::Null;
                out["boxes_user"] = Value::Null;
                if let Some(values) = boxes.as_ref().and_then(|bb| bb.get(n)) {
                    for (key, r) in ["media", "crop", "bleed", "trim", "art"].iter().copied().zip(values) {
                        out["boxes_user"][key] = json!(r);
                        out["boxes"][key] = json!(view_rect(&d.info, n, r.map(|x| x as f32)))
                    }
                }
            }
            out
        })
        .collect()
}
fn remote(d: &baya_pdf_render::RemoteDestination) -> Value {
    use baya_pdf_render::RemoteDestination::*;
    match d {
        Named(name) => json!({"kind":"named","name":name}),
        Page { page, view } => json!({"kind":"page","view":format!("{view:?}"),"page":page1(*page)}),
        Default => json!({"kind":"default"}),
    }
}
type LayerNames<'a> = HashMap<(u32, u16), &'a str>;
fn target(names: &LayerNames<'_>, target: &baya_pdf_render::LinkTarget) -> Value {
    use baya_pdf_render::{LayerOp, LinkTarget::*};
    match target {
        Uri(uri) => json!({"uri":uri}),
        Page(p, _) => json!({"page":page1(*p)}),
        JavaScript(js) => json!({"javascript":js}),
        Other(o) => json!({"other":o}),
        SetLayers { changes, preserve_rb } => {
            let values: Value = changes
                .iter()
                .map(|(state, key)| {
                    let label = match state {
                        LayerOp::On => "on",
                        LayerOp::Off => "off",
                        LayerOp::Toggle => "toggle",
                    };
                    json!({"state":label,"layer":names.get(key)})
                })
                .collect();
            let mut out = json!({"preserve_rb":preserve_rb});
            out["layers"] = values;
            out
        }
        EmbeddedGoTo { source, destination, new_window } => {
            let item = match source {
                AttachmentSource::Annotation { page, index } => json!({"page":page1(*page),"annotation":page1(*index)}),
                AttachmentSource::Document { key } => json!({"name":key}),
            };
            json!({"embedded_file":item,"action":"GoToE","new_window":new_window,"destination":remote(destination)})
        }
        RemoteGoTo { launch, file, destination, new_window } => {
            let action = if *launch { "Launch" } else { "GoToR" };
            json!({"action":action,"remote_document":file,"new_window":new_window,"destination":remote(destination)})
        }
    }
}
fn outline(names: &LayerNames<'_>, items: &[baya_pdf_render::OutlineItem]) -> Value {
    items
        .iter()
        .map(|row| {
            let mut item = json!({"page":row.page.map(page1),"title":row.title});
            item["action"] = row.action.as_ref().map(|t| target(names, t)).unwrap_or_default();
            item["children"] = outline(names, &row.children);
            item
        })
        .collect()
}
pub(crate) fn info(d: &Document, selected: &BTreeSet<usize>) -> Value {
    use baya_pdf_render::{LayerItem, Xfa};
    let v = &d.info;
    let layers: LayerNames<'_> = v.layers.iter().map(|l| (l.id, l.name.as_str())).collect();
    let mut out = json!({
    "pdf_version":v.pdf_version,"file_size":v.file_size,"creator":v.creator,"producer":v.producer,
    "title":v.title,"keywords":v.keywords,"author":v.author,"subject":v.subject,"tagged":v.tagged,
    "outline_more":v.outline_more,"has_javascript":v.has_javascript,
    "xfa":v.xfa.map(|x|if matches!(x,Xfa::Dynamic){"dynamic"}else{"static"}),
    "xfa_scripts_off":d.xfa_scripts_off(),"xfa_warnings":d.xfa_warnings,
    "warnings":v.warnings,"repairs":d.repair_log(),"unreadable_objects":d.unreadable_objects()
    });
    out["document"] = summary(d);
    out["security"] = permissions(d, true);
    out["custom"] = v.custom.iter().map(|(name, value)| json!({"value":value,"name":name})).collect();
    out["open_destination"] = v
        .open_dest
        .as_ref()
        .map(|(n, dst)| json!({"page":page1(*n),"destination":v.pages.get(*n).and_then(|p|destination(dst,p))}))
        .unwrap_or_default();
    out["xfa_layout"] = d.xfa.as_ref().map(|x| json!({"pages":x.pages,"warnings":x.warnings,"fields":x.fields})).unwrap_or_default();
    out["pages"] = pages(d, selected);
    out["outline"] = outline(&layers, &v.outline);
    out["annotations"]=v.annotations.iter().map(|a|{
 let angle=v.pages.get(a.page).map_or(0,|p|p.rotation);
 let rect=view_rect(v,a.page,a.shown_rect(angle));
 json!({"page":page1(a.page),"type":a.subtype,"rect":rect,"author":a.author,"contents":a.contents,"name":a.name,"modified":a.modified,"in_reply_to":a.in_reply_to})
 }).collect();
    out["fields"]=v.fields.iter().map(|f|json!({"kind":format!("{:?}",f.kind),"name":f.name,"tooltip":f.tooltip,"page":f.page.map(page1),"has_actions":f.has_actions,"value":f.value})).collect();
    out["links"] = v
        .links
        .iter()
        .map(|l| {
            let mut link = json!({"page":page1(l.page),"rect":view_rect(v,l.page,l.rect)});
            link["target"] = target(&layers, &l.target);
            link
        })
        .collect();
    out["layers"] = v.layers.iter().map(|l| json!({"initial":l.initial,"name":l.name,"visible":l.visible})).collect();
    out["layer_order"] = v
        .layer_order
        .iter()
        .map(|item| match &item.item {
            LayerItem::Label(label) => json!({"depth":item.depth,"label":label}),
            LayerItem::Layer(idx) => json!({"layer":page1(*idx),"depth":item.depth,"name":v.layers.get(*idx).map(|l|&l.name)}),
        })
        .collect();
    out["transitions"]=v.transitions.iter().map(|t|json!({"page":page1(t.page),"style":t.style.map(|s|s.name()),"display":t.display,"opaque":t.opaque,"scale":t.scale,"direction":t.direction,"duration":t.duration,"inward":t.inward,"horizontal":t.horizontal})).collect();
    out["attachments"] = v
        .attachments
        .iter()
        .map(|a| json!({"key":attachment_key(&a.source),"description":a.description,"size":a.size,"declared_size":a.declared_size,"name":a.name}))
        .collect();
    out["portfolio"] = v
        .portfolio
        .as_ref()
        .map(|p| json!({"view":p.view.name(),"initial":p.initial.and_then(|i|v.attachments.get(i)).map(|a|&a.name)}))
        .unwrap_or_default();
    out["fonts"]=v.fonts.iter().map(|f|json!({"name":f.name,"subset":f.subset,"embedded":f.embedded,"kind":f.kind,"substitution":f.substitution,"substitute":f.substitute,"encoding":f.encoding})).collect();
    out
}
