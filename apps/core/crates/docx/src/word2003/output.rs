use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use document::{Document, picfx::PicFx};
use opc::{LazyPackage, Limits, Rels};
use std::collections::{HashMap, HashSet};
use xml_tree::Node;

const BUDGET: usize = 64 << 20;

#[derive(Default)]
enum SectionOutput {
    #[default]
    Empty,
    Pending(El),
}

impl SectionOutput {
    fn append(&mut self, child: impl Into<Node>) {
        match self {
            Self::Empty => {
                let mut section = El::new("wx:sect");
                section.push(child);
                *self = Self::Pending(section);
            }
            Self::Pending(section) => section.push(child),
        }
    }

    fn finish(&mut self, body: &mut El) {
        if let Self::Pending(section) = std::mem::take(self) {
            body.push(section);
        }
    }
}

struct Bridge<'a> {
    package: LazyPackage<'a>,
    assets: HashMap<String, String>,
    data: Vec<El>,
    notes: [HashMap<String, El>; 2],
    note_ids: [HashMap<String, usize>; 2],
    note_rels: [Rels; 2],
    comments: HashMap<String, El>,
    comment_rels: Rels,
    emitted_comments: HashSet<String>,
    band_content: HashMap<String, (El, usize)>,
    active_bands: HashMap<(String, String), String>,
    band_bytes: usize,
    asset_bytes: usize,
}

pub(crate) fn write(doc: &Document) -> Result<Vec<u8>> {
    let bytes = match crate::write(doc) {
        Err(error @ DocxError::Unsupported("save")) => match output_projection::project(doc)? {
            Some(safe) => crate::write(&safe)?,
            None => return Err(error),
        },
        other => other?,
    };
    let package = LazyPackage::open(&bytes, &Limits::new(20_000, 128 << 20, 512 << 20)).map_err(zip)?;
    let mut bridge = Bridge {
        package,
        assets: HashMap::new(),
        data: Vec::new(),
        notes: Default::default(),
        note_ids: Default::default(),
        note_rels: Default::default(),
        comments: HashMap::new(),
        comment_rels: Rels::default(),
        emitted_comments: HashSet::new(),
        band_content: HashMap::new(),
        active_bands: HashMap::new(),
        band_bytes: 0,
        asset_bytes: 0,
    };
    let main = bridge.part(MAIN)?.ok_or_else(|| DocxError::MissingPart(MAIN.into()))?;
    let source = main.child("w:body").ok_or_else(|| DocxError::MissingPart("w:body".into()))?;
    let rels = bridge.package.rels(MAIN).map_err(zip)?;
    bridge.load_stories(&rels)?;
    let mut target = root("w:wordDocument", LEGACY);
    target.set_attr("xml:space", "preserve");
    bridge.metadata(&mut target)?;
    bridge.extras(&mut target, &rels)?;
    let mut body = El::new("w:body");
    let mut section = SectionOutput::Empty;
    for block in source.elements() {
        if block.is("w:sectPr") {
            section.append(bridge.section(block, &rels)?);
            continue;
        }
        let Some(mut converted) = bridge.element(block, &rels)? else { continue };
        let end = converted.child_mut("w:pPr").and_then(|pr| {
            let at = pr.children.iter().position(|child| matches!(child, Node::El(el) if el.is("w:sectPr")))?;
            Some(pr.children.remove(at))
        });
        section.append(converted);
        if let Some(end) = end {
            section.append(end);
            section.finish(&mut body);
        }
    }
    section.finish(&mut body);
    target.children.extend(bridge.data.into_iter().map(Node::El));
    target.push(body);
    let mut writer = Writer::document();
    writer.raw(r#"<?mso-application progid="Word.Document"?>"#);
    if tree_size(&target) > crate::MAX_XML_FILE {
        return Err(limit());
    }
    writer.tree(&target);
    let bytes = writer.into_bytes();
    if bytes.len() > crate::MAX_XML_FILE {
        return Err(limit());
    }
    Ok(bytes)
}

fn zip(err: opc::Error) -> DocxError {
    if err.is_limit() { limit() } else { DocxError::Zip(err.to_string()) }
}

fn first<'a>(rels: &'a Rels, kind: &str) -> Option<&'a str> {
    rels.list.iter().find(|rel| !rel.external && rel.kind() == kind).map(|rel| rel.target.as_str())
}

fn tree_size(el: &El) -> usize {
    let own = |el: &El| {
        el.name.len() * 2
            + 5
            + el.attrs.iter().map(|(a, v)| a.len() + v.len() + 4).sum::<usize>()
            + el.children
                .iter()
                .map(|child| match child {
                    Node::Text(t) | Node::CData(t) => t.len(),
                    _ => 0,
                })
                .sum::<usize>()
    };
    own(el) + el.descendants().map(own).sum::<usize>()
}

impl Bridge<'_> {
    fn part(&mut self, path: &str) -> Result<Option<El>> {
        let canon = Canonical::new(MODERN);
        self.package.read_xml(path, &options(&canon)).map_err(zip)
    }

    fn metadata(&mut self, out: &mut El) -> Result<()> {
        let Some(core) = self.part("docProps/core.xml")? else { return Ok(()) };
        let mut metadata = El::new("o:DocumentProperties");
        for &(old, new) in CORE {
            if let Some(value) = core.child(new) {
                metadata.push(El::new(old).with_text(value.text()));
            }
        }
        out.push(metadata);
        Ok(())
    }

    fn load_stories(&mut self, rels: &Rels) -> Result<()> {
        for (idx, kind) in ["footnotes", "endnotes"].into_iter().enumerate() {
            if let Some(path) = first(rels, kind)
                && let Some(part) = self.part(path)?
            {
                self.notes[idx] = records(part);
                self.note_rels[idx] = self.package.rels(path).map_err(zip)?;
            }
        }
        if let Some(path) = first(rels, "comments")
            && let Some(part) = self.part(path)?
        {
            self.comments = records(part);
            self.comment_rels = self.package.rels(path).map_err(zip)?;
        }
        Ok(())
    }

    fn extras(&mut self, output: &mut El, rels: &Rels) -> Result<()> {
        if let Some(path) = first(rels, "numbering")
            && let Some(styles) = self.part(path)?
        {
            let mut lists = El::new("w:lists");
            self.children(&styles, &mut lists, &Rels::default())?;
            output.push(lists);
        }
        if let Some(path) = first(rels, "styles")
            && let Some(styles) = self.part(path)?
        {
            let mut legacy = El::new("w:styles");
            self.children(&styles, &mut legacy, &Rels::default())?;
            output.push(legacy);
        }
        if let Some(path) = first(rels, "settings")
            && let Some(settings) = self.part(path)?
        {
            let mut legacy = El::new("w:docPr");
            self.children(&settings, &mut legacy, &Rels::default())?;
            output.push(legacy);
        }
        Ok(())
    }

    fn section(&mut self, section: &El, rels: &Rels) -> Result<El> {
        let mut result = El::new("w:sectPr");
        for child in section.elements() {
            if matches!(child.name.as_str(), "w:headerReference" | "w:footerReference") {
                let Some(path) = child.attr("r:id").and_then(|id| rels.target(id)) else { continue };
                let tag = if child.is("w:headerReference") { "w:hdr" } else { "w:ftr" };
                let variant = match child.attr("w:type") {
                    Some("even") => "even",
                    Some("first") => "first",
                    _ => "odd",
                };
                let key = (tag.to_string(), variant.to_string());
                if self.active_bands.get(&key).is_some_and(|active| active == path) {
                    continue;
                }
                self.active_bands.insert(key, path.to_owned());
                if !self.band_content.contains_key(path) {
                    let Some(content) = self.part(path)? else { continue };
                    let mut band = El::new(tag);
                    let rels = self.package.rels(path).map_err(zip)?;
                    self.children(&content, &mut band, &rels)?;
                    let bytes = tree_size(&band);
                    self.band_content.insert(path.to_owned(), (band, bytes));
                }
                if let Some((band, bytes)) = self.band_content.get(path) {
                    self.band_bytes = self.band_bytes.checked_add(*bytes).filter(|&n| n < BUDGET).ok_or_else(limit)?;
                    result.push(band.clone().with_attr("w:type", variant));
                }
            } else if let Some(child) = self.element(child, rels)? {
                result.push(child);
            }
        }
        Ok(result)
    }

    fn children(&mut self, parent: &El, target: &mut El, rels: &Rels) -> Result<()> {
        for child in &parent.children {
            match child {
                Node::El(child) if child.is("w:sdt") => {
                    if let Some(content) = child.child("w:sdtContent") {
                        self.children(content, target, rels)?;
                    }
                }
                Node::El(child) if child.is("mc:AlternateContent") => {
                    if let Some(content) = child.child("mc:Fallback").or_else(|| child.child("mc:Choice")) {
                        self.children(content, target, rels)?;
                    }
                }
                Node::El(child) if matches!(child.name.as_str(), "m:oMath" | "m:oMathPara") => {
                    let mut text = String::new();
                    for segment in child.descendants().filter(|el| el.is("m:t")) {
                        text.push_str(&segment.text());
                    }
                    if !text.is_empty() {
                        target.push(El::new("w:r").with_child(El::new("w:t").with_text(text)));
                    }
                }
                Node::El(child) => {
                    if let Some(el) = self.element(child, rels)? {
                        target.push(el);
                    }
                }
                Node::Text(_) | Node::CData(_) if matches!(parent.name.as_str(), "w:t" | "w:delText" | "w:instrText" | "w:delInstrText") => {
                    target.push(child.clone())
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn element(&mut self, old: &El, rels: &Rels) -> Result<Option<El>> {
        let mut new = El { name: old.name.clone(), attrs: old.attrs.clone(), children: Vec::new() };
        names(&mut new, false);
        new.attrs.retain(|(key, _)| matches!(key.split_once(':'), None | Some(("w" | "v" | "o" | "xml", _))));
        match old.name.as_str() {
            "w:docDefaults" | "w:latentStyles" | "w:compat" | "w:footnote" | "w:endnote" => return Ok(None),
            "w:sectPr" => return self.section(old, rels).map(Some),
            "w:footnoteReference" | "w:endnoteReference" => return self.note(old),
            "w:drawing" => return self.drawing(old, rels),
            "w:pict" => {}
            "v:imagedata" => {
                if let Some(path) = old.attr("r:id").and_then(|id| rels.target(id))
                    && let Some(asset) = self.asset(path)?
                {
                    new.set_attr("src", asset);
                }
            }
            "w:hyperlink" => {
                new = El::new("w:hlink");
                if let Some(href) = old
                    .attr("r:id")
                    .and_then(|id| rels.by_id(id))
                    .filter(|rel| rel.external)
                    .map(|rel| rel.target.as_str())
                    .filter(|href| document::link::is_safe_href(href))
                {
                    new.set_attr("w:dest", href);
                }
                if let Some(anchor) = old.attr("w:anchor") {
                    new.set_attr("w:bookmark", anchor);
                }
                if let Some(tip) = old.attr("w:tooltip") {
                    new.set_attr("w:screenTip", tip);
                }
            }
            "w:numFmt" => {
                let format = old.attr("w:val").unwrap_or("decimal");
                new = El::new("w:nfc").with_attr("w:val", FORMATS.iter().find(|(_, value)| *value == format).map_or(0, |(n, _)| *n));
            }
            "w:multiLevelType" => {
                let value = match old.attr("w:val") {
                    Some("hybridMultilevel") => "HybridMultilevel",
                    Some("multilevel") => "Multilevel",
                    _ => "SingleLevel",
                };
                new.set_attr("w:val", value);
            }
            "w:bookmarkStart" | "w:bookmarkEnd" | "w:commentRangeStart" | "w:commentRangeEnd" | "w:commentReference" | "w:ins" | "w:del" => {
                return self.annotation(old, rels);
            }
            name if !name.starts_with("w:") && !name.starts_with("v:") && !name.starts_with("o:") => return Ok(None),
            _ => {}
        }
        self.children(old, &mut new, rels)?;
        Ok(Some(new))
    }

    fn note(&mut self, old: &El) -> Result<Option<El>> {
        let index = usize::from(old.is("w:endnoteReference"));
        let name = if index == 0 { "w:footnote" } else { "w:endnote" };
        let Some(id) = old.attr("w:id") else { return Ok(None) };
        if let Some(index) = self.note_ids[index].get(id) {
            return Ok(Some(El::new(name).with_attr("wx:ref", index)));
        }
        let ordinal = self.note_ids[index].len() + 1;
        self.note_ids[index].insert(id.to_owned(), ordinal);
        let Some(content) = self.notes[index].remove(id) else { return Ok(None) };
        let rels = std::mem::take(&mut self.note_rels[index]);
        let mut new = El::new(name);
        self.children(&content, &mut new, &rels)?;
        self.note_rels[index] = rels;
        Ok(Some(new))
    }

    fn annotation(&mut self, old: &El, rels: &Rels) -> Result<Option<El>> {
        let Some(id) = old.attr("w:id") else {
            return Ok(None);
        };
        let typ = match old.name.as_str() {
            "w:bookmarkStart" => "Word.Bookmark.Start",
            "w:bookmarkEnd" => "Word.Bookmark.End",
            "w:commentRangeStart" => "Word.Comment.Start",
            "w:commentRangeEnd" => "Word.Comment.End",
            "w:commentReference" => "Word.Comment",
            "w:ins" => "Word.Insertion",
            _ => "Word.Deletion",
        };
        let annotation = |src: &El| {
            let mut ann = El::new("aml:annotation").with_attr("aml:id", id).with_attr("w:type", typ);
            for (old, new) in [("w:name", "w:name"), ("w:author", "aml:author"), ("w:initials", "w:initials"), ("w:date", "aml:createdate")] {
                if let Some(value) = src.attr(old) {
                    ann.set_attr(new, value);
                }
            }
            ann
        };
        if typ == "Word.Comment" {
            if !self.emitted_comments.insert(id.to_owned()) {
                return Ok(None);
            }
            let Some(comment) = self.comments.remove(id) else {
                return Ok(None);
            };
            let mut ann = annotation(&comment);
            let mut content = El::new("aml:content");
            let rels = std::mem::take(&mut self.comment_rels);
            self.children(&comment, &mut content, &rels)?;
            self.comment_rels = rels;
            ann.push(content);
            return Ok(Some(ann));
        }
        let mut ann = annotation(old);
        if matches!(typ, "Word.Insertion" | "Word.Deletion") {
            let mut content = El::new("aml:content");
            self.children(old, &mut content, rels)?;
            ann.push(content);
        }
        Ok(Some(ann))
    }

    fn asset(&mut self, path: &str) -> Result<Option<String>> {
        if let Some(name) = self.assets.get(path) {
            return Ok(Some(name.clone()));
        }
        let Some(bytes) = self.package.read(path).map_err(zip)? else {
            return Ok(None);
        };
        self.asset_bytes = self.asset_bytes.checked_add(bytes.len()).filter(|&n| n <= 256 << 20).ok_or_else(limit)?;
        let ext = path.rsplit('.').next().filter(|ext| ext.len() <= 8 && ext.bytes().all(|b| b.is_ascii_alphanumeric())).unwrap_or("bin");
        let name = format!("wordml://{:08}.{ext}", self.assets.len() + 1);
        self.data.push(El::new("w:binData").with_attr("w:name", &name).with_text(STANDARD.encode(bytes)));
        self.assets.insert(path.to_owned(), name.clone());
        Ok(Some(name))
    }

    fn drawing(&mut self, old: &El, rels: &Rels) -> Result<Option<El>> {
        let Some(blip) = old.descendants().find(|el| el.is("a:blip")) else {
            return Ok(None);
        };
        let Some(path) = blip.attr("r:embed").and_then(|id| rels.target(id)) else {
            return Ok(None);
        };
        let Some(asset) = self.asset(path)? else {
            return Ok(None);
        };
        let extent = old.descendants().find(|el| el.is("wp:extent"));
        let dimension = |attr| extent.and_then(|e| e.attr(attr)).and_then(|n| n.parse::<u32>().ok()).map_or(0., |x| f64::from(x) / 12700.);
        let placement = old.descendants().find(|el| el.is("wp:anchor"));
        let mut style = format!("width:{}pt;height:{}pt", dimension("cx"), dimension("cy"));
        if let Some(placement) = placement {
            style.push_str(";position:absolute");
            for (tag, side) in [("wp:positionH", "margin-left"), ("wp:positionV", "margin-top")] {
                if let Some(offset) = placement.child(tag).and_then(|el| el.child("wp:posOffset")).and_then(|el| el.text().parse::<i32>().ok()) {
                    use std::fmt::Write as _;
                    let _ = write!(style, ";{side}:{}pt", f64::from(offset) / 12700.);
                }
            }
        }
        let mut image = El::new("v:imagedata").with_attr("src", asset);
        if let Some(caption) = old.descendants().find(|el| el.is("wp:docPr")).and_then(|e| e.attr("descr")) {
            image.set_attr("o:title", caption);
        }
        if let Some(lum) = blip.child("a:lum") {
            let effects = PicFx::new(lum.attr_i32("bright").unwrap_or_default(), lum.attr_i32("contrast").unwrap_or_default(), 0);
            let (gain, black) = effects.to_vml();
            image.set_attr("gain", fixed(gain));
            image.set_attr("blacklevel", fixed(black));
        }
        if let Some(crop) = old.descendants().find(|el| el.is("a:srcRect")) {
            for (key, value) in [("l", "cropleft"), ("t", "croptop"), ("r", "cropright"), ("b", "cropbottom")] {
                if let Some(n) = crop.attr_i32(key) {
                    image.set_attr(value, fixed(f64::from(n) / 100000.));
                }
            }
        }
        Ok(Some(El::new("w:pict").with_child(El::new("v:shape").with_attr("style", style).with_child(image))))
    }
}

fn fixed(value: f64) -> String {
    format!("{}f", (value * 65536.).round() as i32)
}

fn records(part: El) -> HashMap<String, El> {
    part.children
        .into_iter()
        .filter_map(|child| match child {
            Node::El(el) => Some((el.attr("w:id")?.to_owned(), el)),
            _ => None,
        })
        .collect()
}
