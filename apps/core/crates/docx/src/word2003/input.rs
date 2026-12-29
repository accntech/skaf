use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use document::Document;
use opc::{PackageOut, RelsOut};
use std::collections::{HashMap, HashSet};
use xml_tree::Node;

const PARTS: usize = 20_000;
const MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

#[derive(Default)]
struct Bridge {
    package: PackageOut,
    main_rels: RelsOut,
    assets: HashMap<String, String>,
    comments: Vec<El>,
    comment_ids: HashSet<String>,
    notes: [Vec<El>; 2],
    note_rels: [RelsOut; 2],
    comment_rels: RelsOut,
    note_ids: [HashMap<String, String>; 2],
    bands: usize,
}

pub(crate) fn read(data: &[u8]) -> Result<Document> {
    let canon = Canonical::new(LEGACY);
    let legacy = options(&canon).parse(data).map_err(|e| if e.is_limit() { limit() } else { invalid(e) })?;
    if !legacy.is("w:wordDocument") {
        return Err(DocxError::NotWordXml);
    }
    let body = legacy.child("w:body").ok_or_else(|| DocxError::MissingPart("w:body".into()))?;
    let mut bridge = Bridge::default();
    bridge.media(&legacy)?;
    let mut main_rels = RelsOut::default();
    let mut document = root("w:document", MODERN);
    let mut converted = El::new("w:body");
    let mut section = None;
    for el in body.elements() {
        if el.is("wx:sect") {
            for block in el.elements() {
                bridge.body(block, &mut converted, &mut section, &mut main_rels)?;
            }
        } else {
            bridge.body(el, &mut converted, &mut section, &mut main_rels)?;
        }
    }
    if let Some(section) = section {
        converted.push(section);
    }
    document.push(converted);
    bridge.main_rels = main_rels;
    bridge.extras(&legacy)?;
    let mut top = RelsOut::default();
    top.add("officeDocument", MAIN, false);
    if let Some(properties) = legacy.child("o:DocumentProperties") {
        let mut core = root("cp:coreProperties", MODERN);
        for &(old, new) in CORE {
            if let Some(value) = properties.child(old) {
                core.push(El::new(new).with_text(value.text()));
            }
        }
        top.add("http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties", "docProps/core.xml", false);
        bridge.package.xml_part("docProps/core.xml", "application/vnd.openxmlformats-package.core-properties+xml", xml(&core));
    }
    bridge.package.rels("", &top);
    bridge.package.rels(MAIN, &bridge.main_rels);
    bridge.package.xml_part(MAIN, crate::Flavor::Document.main_content_type(), xml(&document));
    crate::read(&bridge.package.finish().map_err(|err| DocxError::Zip(err.to_string()))?)
}

impl Bridge {
    fn media(&mut self, legacy: &El) -> Result<()> {
        let mut left = 256 << 20;
        for bin in legacy.descendants().filter(|el| el.is("w:binData")) {
            let Some(name) = bin.attr("w:name").filter(|name| name.len() <= 1024 && !self.assets.contains_key(*name)) else { continue };
            if self.assets.len() >= PARTS {
                return Err(limit());
            }
            let payload = bin.text();
            if payload.len() > left * 2 {
                return Err(limit());
            }
            let mut compact = Vec::new();
            let encoded = if payload.bytes().any(|b| b.is_ascii_whitespace()) {
                compact.extend(payload.bytes().filter(|b| !b.is_ascii_whitespace()));
                compact.as_slice()
            } else {
                payload.as_bytes()
            };
            let Ok(bytes) = STANDARD.decode(encoded) else { continue };
            left = left.checked_sub(bytes.len()).ok_or_else(limit)?;
            let ext = name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
            let (ext, mime) = match ext.as_str() {
                "png" => ("png", "image/png"),
                "jpg" | "jpeg" => ("jpeg", "image/jpeg"),
                "gif" => ("gif", "image/gif"),
                "bmp" => ("bmp", "image/bmp"),
                "tif" | "tiff" => ("tiff", "image/tiff"),
                "wmf" => ("wmf", "image/x-wmf"),
                "emf" => ("emf", "image/x-emf"),
                "svg" => ("svg", "image/svg+xml"),
                "bin" => ("bin", "application/octet-stream"),
                _ => ("png", "image/png"),
            };
            let part = format!("word/media/wml{}.{ext}", self.assets.len() + 1);
            self.package.binary(&part, mime, bytes);
            self.assets.insert(name.to_owned(), format!("/{part}"));
        }
        Ok(())
    }

    fn body(&mut self, block: &El, output: &mut El, section: &mut Option<El>, rels: &mut RelsOut) -> Result<()> {
        if block.is("w:sectPr") {
            *section = Some(self.section(block, rels)?);
            return Ok(());
        }
        if let Some(previous) = section.take() {
            let paragraph = match output.children.last_mut() {
                Some(Node::El(last)) if last.is("w:p") && last.child("w:pPr").and_then(|e| e.child("w:sectPr")).is_none() => last,
                _ => {
                    output.push(El::new("w:p"));
                    let Some(Node::El(last)) = output.children.last_mut() else {
                        return Err(DocxError::Xml("Could not create the paragraph for a section break.".into()));
                    };
                    last
                }
            };
            if paragraph.child("w:pPr").is_none() {
                paragraph.children.insert(0, El::new("w:pPr").into());
            }
            if let Some(props) = paragraph.child_mut("w:pPr") {
                props.push(previous);
            }
        }
        if let Some(el) = self.element(block, rels)? {
            output.push(el);
        }
        Ok(())
    }

    fn section(&mut self, old: &El, rels: &mut RelsOut) -> Result<El> {
        let mut section = El::new("w:sectPr");
        let mut references = Vec::new();
        for record in old.elements() {
            if matches!(record.name.as_str(), "w:hdr" | "w:ftr") {
                self.bands += 1;
                if self.bands > PARTS {
                    return Err(limit());
                }
                let header = record.is("w:hdr");
                let kind = if header { "header" } else { "footer" };
                let name = format!("word/{kind}{}.xml", self.bands);
                let mut band_rels = RelsOut::default();
                let mut part = root(if header { "w:hdr" } else { "w:ftr" }, MODERN);
                self.children(record, &mut part, &mut band_rels)?;
                self.package.xml_part(&name, &format!("{MIME}.{kind}+xml"), xml(&part));
                self.package.rels(&name, &band_rels);
                let id = rels.add(kind, &format!("/{name}"), false);
                let typ = match record.attr("w:type") {
                    Some("even" | "left") => "even",
                    Some("first") => "first",
                    _ => "default",
                };
                references.push(El::new(format!("w:{kind}Reference")).with_attr("w:type", typ).with_attr("r:id", id).into());
            } else if let Some(el) = self.element(record, rels)? {
                section.push(el);
            }
        }
        section.children.splice(0..0, references);
        Ok(section)
    }

    fn children(&mut self, old: &El, new: &mut El, rels: &mut RelsOut) -> Result<()> {
        let is_text = matches!(old.name.as_str(), "w:t" | "w:delText" | "w:instrText" | "w:delInstrText");
        for child in &old.children {
            match child {
                Node::El(child) => {
                    if let Some(el) = self.element(child, rels)? {
                        new.push(el);
                    }
                }
                Node::Text(_) | Node::CData(_) if is_text => new.push(child.clone()),
                _ => {}
            }
        }
        Ok(())
    }

    fn element(&mut self, old: &El, rels: &mut RelsOut) -> Result<Option<El>> {
        let mut new = El { name: old.name.clone(), attrs: old.attrs.clone(), children: Vec::new() };
        names(&mut new, true);
        match old.name.as_str() {
            "w:binData" | "wx:t" | "wx:uiName" | "w:versionOfBuiltInStyleNames" => return Ok(None),
            "w:sectPr" => return self.section(old, rels).map(Some),
            "w:footnote" | "w:endnote" => return self.note(old).map(Some),
            "aml:annotation" => return self.annotation(old, rels),
            "w:hlink" => {
                new = El::new("w:hyperlink");
                if let Some(uri) = old.attr("w:dest").filter(|uri| uri.len() <= 8192 && document::link::is_safe_href(uri)) {
                    if let Some(anchor) = uri.strip_prefix('#') {
                        new.set_attr("w:anchor", anchor);
                    } else {
                        new.set_attr("r:id", rels.add("hyperlink", uri, true));
                    }
                }
                if let Some(anchor) = old.attr("w:bookmark") {
                    new.set_attr("w:anchor", anchor);
                }
                if let Some(tip) = old.attr("w:screenTip") {
                    new.set_attr("w:tooltip", tip);
                }
            }
            "v:imagedata" => {
                if let Some(src) = old.attr("src").and_then(|src| self.assets.get(src)) {
                    new.set_attr("r:id", rels.add("image", src, false));
                }
                new.remove_attr("src");
            }
            "w:listDef" | "w:list" => {}
            "w:plt" => {
                let value = match new.attr("w:val") {
                    Some("HybridMultilevel") => "hybridMultilevel",
                    Some("Multilevel") => "multilevel",
                    _ => "singleLevel",
                };
                new.set_attr("w:val", value);
            }
            "w:nfc" => {
                new.name = "w:numFmt".into();
                let n = old.attr_u32("w:val");
                new.set_attr("w:val", FORMATS.iter().find(|&&(v, _)| Some(u32::from(v)) == n).map_or("decimal", |(_, value)| *value));
            }
            "wx:font" => {
                let value = old.attr("wx:val").unwrap_or_default();
                return Ok(Some(El::new("w:rFonts").with_attr("w:ascii", value).with_attr("w:hAnsi", value)));
            }
            name if name.starts_with("?:") || name.starts_with("wx:") => return Ok(None),
            _ => {}
        }
        self.children(old, &mut new, rels)?;
        Ok(Some(new))
    }

    fn note(&mut self, old: &El) -> Result<El> {
        let end = old.is("w:endnote");
        let index = usize::from(end);
        let reference = if end { "w:endnoteReference" } else { "w:footnoteReference" };
        if let Some(id) = old.attr("wx:ref").and_then(|r| self.note_ids[index].get(r)) {
            return Ok(entry(reference, id));
        }
        if self.notes[index].len() >= PARTS {
            return Err(limit());
        }
        let id = (self.notes[index].len() + 1).to_string();
        self.note_ids[index].insert(old.attr("wx:id").unwrap_or(&id).to_owned(), id.clone());
        let at = self.notes[index].len();
        self.notes[index].push(El::default());
        let mut content = entry(&old.name, &id);
        let mut note_rels = std::mem::take(&mut self.note_rels[index]);
        self.children(old, &mut content, &mut note_rels)?;
        self.note_rels[index] = note_rels;
        self.notes[index][at] = content;
        Ok(entry(reference, &id))
    }

    fn annotation(&mut self, ann: &El, rels: &mut RelsOut) -> Result<Option<El>> {
        let Some(id) = ann.attr("aml:id").or_else(|| ann.attr("w:id")).filter(|s| s.len() <= 16 && s.parse::<i32>().is_ok()) else {
            return Ok(None);
        };
        let typ = ann.attr("w:type").unwrap_or_default();
        let name = match typ {
            "Word.Bookmark.Start" => "w:bookmarkStart",
            "Word.Bookmark.End" => "w:bookmarkEnd",
            "Word.Comment.Start" => "w:commentRangeStart",
            "Word.Comment.End" => "w:commentRangeEnd",
            "Word.Insertion" => "w:ins",
            "Word.Deletion" => "w:del",
            "Word.Comment" => "w:commentReference",
            _ => return Ok(None),
        };
        let mut result = entry(name, id);
        if let Some(name) = ann.attr("w:name") {
            result.set_attr("w:name", name);
        }
        let author = ann.attr("aml:author").unwrap_or_default();
        if matches!(typ, "Word.Insertion" | "Word.Deletion") {
            result.set_attr("w:author", author);
            if let Some(date) = ann.attr("aml:createdate") {
                result.set_attr("w:date", date);
            }
            if let Some(content) = ann.child("aml:content") {
                self.children(content, &mut result, rels)?;
                if typ == "Word.Deletion" {
                    for run in &mut result.children {
                        if let Node::El(run) = run {
                            for text in &mut run.children {
                                if let Node::El(text) = text
                                    && text.is("w:t")
                                {
                                    text.name = "w:delText".into();
                                }
                            }
                        }
                    }
                }
            }
        } else if typ == "Word.Comment" && self.comment_ids.insert(id.to_owned()) {
            if self.comments.len() >= PARTS {
                return Err(limit());
            }
            let mut comment = entry("w:comment", id).with_attr("w:author", author);
            if let Some(initials) = ann.attr("w:initials") {
                comment.set_attr("w:initials", initials);
            }
            if let Some(date) = ann.attr("aml:createdate") {
                comment.set_attr("w:date", date);
            }
            if let Some(content) = ann.child("aml:content") {
                let mut comment_rels = std::mem::take(&mut self.comment_rels);
                self.children(content, &mut comment, &mut comment_rels)?;
                self.comment_rels = comment_rels;
            }
            self.comments.push(comment);
        }
        Ok(Some(result))
    }

    fn extras(&mut self, legacy: &El) -> Result<()> {
        if let Some(styles) = legacy.child("w:styles") {
            let mut styling = root("w:styles", MODERN);
            let mut unused = RelsOut::default();
            if let Some(fonts) = legacy.child("w:fonts").and_then(|e| e.child("w:defaultFonts")) {
                let mut fonts = El { name: "w:rFonts".into(), attrs: fonts.attrs.clone(), children: Vec::new() };
                names(&mut fonts, true);
                styling.push(El::new("w:docDefaults").with_child(El::new("w:rPrDefault").with_child(El::new("w:rPr").with_child(fonts))));
            }
            self.children(styles, &mut styling, &mut unused)?;
            self.part("styles", &styling);
        }
        if let Some(lists) = legacy.child("w:lists") {
            let mut numbering = root("w:numbering", MODERN);
            self.children(lists, &mut numbering, &mut RelsOut::default())?;
            self.part("numbering", &numbering);
        }
        if let Some(settings) = legacy.child("w:docPr") {
            let mut converted = root("w:settings", MODERN);
            for record in settings.elements() {
                if record.is("w:view") && record.attr("w:val") == Some("print") && record.attrs.len() == 1 && record.children.is_empty() {
                    continue;
                }
                if matches!(record.name.as_str(), "w:footnotePr" | "w:endnotePr") {
                    let mut props = El::new(&record.name);
                    for child in record.elements().filter(|el| !matches!(el.name.as_str(), "w:footnote" | "w:endnote")) {
                        if let Some(child) = self.element(child, &mut RelsOut::default())? {
                            props.push(child);
                        }
                    }
                    converted.push(props);
                } else if let Some(record) = self.element(record, &mut RelsOut::default())? {
                    converted.push(record);
                }
            }
            self.part("settings", &converted);
        }
        for (index, kind) in ["footnotes", "endnotes"].into_iter().enumerate() {
            if !self.notes[index].is_empty() {
                let mut notes = root(&format!("w:{kind}"), MODERN);
                notes.children.extend(std::mem::take(&mut self.notes[index]).into_iter().map(Node::El));
                self.part(kind, &notes);
                self.package.rels(&format!("word/{kind}.xml"), &self.note_rels[index]);
            }
        }
        if !self.comments.is_empty() {
            let mut comments = root("w:comments", MODERN);
            comments.children.extend(std::mem::take(&mut self.comments).into_iter().map(Node::El));
            self.part("comments", &comments);
            self.package.rels("word/comments.xml", &self.comment_rels);
        }
        Ok(())
    }

    fn part(&mut self, name: &str, el: &El) {
        let file = format!("word/{name}.xml");
        self.package.xml_part(&file, &format!("{MIME}.{name}+xml"), xml(el));
        self.main_rels.add(name, &format!("/{file}"), false);
    }
}
