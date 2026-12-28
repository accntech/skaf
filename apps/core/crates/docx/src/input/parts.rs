//! Bounded reads of the parts a directly imported story refers to.
use super::{El, chart, formatting, review::Review};
use document::{Document, InlineObject, PartKind, chart::ChartSpec, graphic::Graphic};
use opc::{LazyPackage, Rel, Rels, normalize, rels_path};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

mod drawing;
mod repair;
pub(super) fn chart_choice(node: &El) -> Option<&El> {
    (node.name == "mc:AlternateContent").then_some(())?;
    node.children("mc:Choice").find(|c| {
        matches!(c.attr("Requires"), Some("cx" | "cx1"))
            && (c.find("cx:chart").is_some()
                || c.find("a:graphicData").is_some_and(|data| data.attr("uri") == Some(crate::linked_chart::EXT) && data.child("c:chart").is_some()))
    })
}
pub(crate) mod ole;
mod vml;
mod vml_picture;

const MAX_IMAGE_BYTES: u64 = 16 << 20;
const DRAWING_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const SHAPE_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";

pub(super) const PREFIXES: &[(&str, &str)] = &[
    ("w", super::NS),
    ("r", "http://schemas.openxmlformats.org/officeDocument/2006/relationships"),
    ("wp", SHAPE_NS),
    ("a", DRAWING_NS),
    ("c", chart::NS),
    ("c", chart::STRICT_NS),
    ("dgm", crate::diagram_parts::NS),
    ("cx", crate::linked_chart::EXT),
    ("cx1", "http://schemas.microsoft.com/office/drawing/2015/9/8/chartex"),
    ("m", equations::omml::MATH_NS),
    ("pic", PIC_NS),
    ("mc", "http://schemas.openxmlformats.org/markup-compatibility/2006"),
    ("w14", "http://schemas.microsoft.com/office/word/2010/wordml"),
    ("w15", "http://schemas.microsoft.com/office/word/2012/wordml"),
    ("w15", "http://schemas.microsoft.com/office/word/2010/11/wordml"),
    ("a14", "http://schemas.microsoft.com/office/drawing/2010/main"),
    ("wps", drawing::WPS),
    ("wpg", drawing::WPG),
    ("wpi", crate::ink::NAMESPACE),
    ("adec", "http://schemas.microsoft.com/office/drawing/2017/decorative"),
    ("a16", crate::DRAWING_CREATION_NS),
    ("sdf", "urn:skaf:docs:freeform"),
    ("sqr", crate::QR_PICTURE_NS),
    ("wpc", drawing::WPC),
    ("v", "urn:schemas-microsoft-com:vml"),
    ("o", "urn:schemas-microsoft-com:office:office"),
    ("w10", "urn:schemas-microsoft-com:office:word"),
    ("wne", "http://schemas.microsoft.com/office/word/2006/wordml"),
    ("wp14", "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing"),
    ("wp", "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing"),
    ("a", "http://purl.oclc.org/ooxml/drawingml/main"),
    ("pic", "http://purl.oclc.org/ooxml/drawingml/picture"),
    ("w", "http://purl.oclc.org/ooxml/wordprocessingml/main"),
    ("r", "http://purl.oclc.org/ooxml/officeDocument/relationships"),
    ("w16", "http://schemas.microsoft.com/office/word/2018/wordml"),
    ("cei", "http://schemas.microsoft.com/office/word/2026/wordml/cei"),
    ("w16sdtfl", "http://schemas.microsoft.com/office/word/2024/wordml/sdtformatlock"),
    ("w16sdtdh", "http://schemas.microsoft.com/office/word/2020/wordml/sdtdatahash"),
    ("skaf", "urn:skaf-docs:field-view"),
    ("w16se", "http://schemas.microsoft.com/office/word/2015/wordml/symex"),
    ("w16cid", "http://schemas.microsoft.com/office/word/2016/wordml/cid"),
    ("w16cex", "http://schemas.microsoft.com/office/word/2018/wordml/cex"),
    ("w16du", "http://schemas.microsoft.com/office/word/2023/wordml/word16du"),
];

#[derive(Default)]
pub(super) struct Cache {
    pub note_references: Arc<super::notes::References>,
    pub revision_pool: super::review::RevisionPool,
    pub files: HashSet<String>,
    ole_files: HashSet<String>,
    ole_bytes: usize,
    pub drawing_theme: Option<El>,
    inherited_shape_fill: Option<document::fill::Fill>,
    pub ink_files: HashSet<String>,
    ink_work: usize,
    pub repair_lines: Option<usize>,
    pub story_ids: HashMap<String, u32>,
    images: HashMap<String, String>,
    charts: HashMap<String, ChartFrames>,
    linked: HashMap<(String, u32, u32), Arc<Graphic>>,
    linked_bytes: usize,
    chart_records: std::collections::BTreeMap<String, Vec<document::graphic::EmbeddedRef>>,
    chart_work: usize,
    box_depth: usize,
    drawing_chains: std::collections::BTreeMap<(u32, u32), u32>,
    drawing_budget: usize,
    prune_shape_ids: bool,
    picture_story: Option<String>,
    in_band: bool,
}

struct ChartFrames {
    spec: Arc<ChartSpec>,
    previews: HashMap<(u32, u32), Arc<Graphic>>,
}

impl Cache {
    fn use_file(&mut self, name: &str) {
        self.files.insert(normalize(name));
    }

    pub(super) fn all_files_known(&self, pkg: &LazyPackage<'_>, base: &[&str]) -> bool {
        pkg.names().iter().all(|name| base.iter().any(|item| name.eq_ignore_ascii_case(item)) || self.files.contains(*name))
    }

    fn image(&mut self, node: &El, pkg: &mut LazyPackage<'_>, rels: &Rels, doc: &mut Document) -> Option<Option<InlineObject>> {
        if !node.attrs.is_empty() {
            return None;
        }
        let drawing = only_child(node, "wp:inline")?;
        if !drawing.attrs.is_empty() {
            return None;
        }
        let mut extent = None;
        let mut description = None;
        let mut graphic = None;
        for child in drawing.elements() {
            match child.name.as_str() {
                "wp:extent" if extent.is_none() => {
                    formatting::leaf(child, &["cx", "cy"])?;
                    extent = Some((points(child.attr_u32("cx")?)?, points(child.attr_u32("cy")?)?));
                }
                "wp:docPr" if description.is_none() => {
                    formatting::leaf(child, &["id", "name", "descr", "title"])?;
                    description = Some((child.attr("descr").unwrap_or_default(), child.attr("title").unwrap_or_default()));
                }
                "a:graphic" if graphic.is_none() && child.attrs.is_empty() => graphic = Some(child),
                _ => return None,
            }
        }
        let (width, height) = extent?;
        let (alt, title) = description.unwrap_or_default();
        if alt.len() + title.len() > 8192 {
            return None;
        }
        let gdata = only_child(graphic?, "a:graphicData")?;
        if gdata.attrs.len() != 1 {
            return None;
        }
        if gdata.attr("uri")? == chart::NS {
            let reference = only_child(gdata, "c:chart")?;
            formatting::leaf(reference, &["r:id"])?;
            let relation = rels.by_id(reference.attr("r:id")?)?;
            if relation.kind() != "chart" || relation.external {
                return None;
            }
            let graphic = self.load_chart(pkg, &relation.target, (width, height), &doc.settings.theme_colors)?;
            let mut float = document::para::Float::default();
            float.alt.title = title.to_owned();
            return Some(Some(InlineObject::Graphic { w: width, h: height, alt: alt.to_owned(), float, graphic }));
        }
        if gdata.attr("uri")? != PIC_NS {
            return None;
        }
        let picture = only_child(gdata, "pic:pic")?;
        if !picture.attrs.is_empty() {
            return None;
        }
        let mut source = None;
        let mut crop = [0.; 4];
        for child in picture.elements() {
            match child.name.as_str() {
                "pic:nvPicPr" if plain_properties(child)? => (),
                "pic:spPr" if plain_transform(child)? => (),
                "pic:blipFill" if child.attrs.is_empty() && source.is_none() => {
                    for property in child.elements() {
                        match property.name.as_str() {
                            "a:blip" if source.is_none() => {
                                formatting::leaf(property, &["r:embed", "r:link"])?;
                                source = Some(match property.attr("r:embed") {
                                    Some(id) => (id, false),
                                    None => (property.attr("r:link")?, true),
                                });
                            }
                            "a:srcRect" => {
                                formatting::leaf(property, &["l", "t", "r", "b"])?;
                                for (key, slot) in ["l", "t", "r", "b"].into_iter().zip(&mut crop) {
                                    if let Some(raw) = property.attr(key) {
                                        *slot = formatting::measure(raw, 100_000., 0, 100_000)?;
                                    }
                                }
                            }
                            "a:stretch" if property.attrs.is_empty() => formatting::leaf(only_child(property, "a:fillRect")?, &[])?,
                            _ => return None,
                        }
                    }
                }
                _ => return None,
            }
        }
        let (id, linked) = source?;
        let Some(path) = self.image_target(pkg, rels, doc, id, linked) else {
            return Some(None);
        };
        let key = self.load_image(pkg, path, doc)?;
        let mut float = document::para::Float::default();
        float.alt.title = title.to_owned();
        Some(Some(InlineObject::Image { media: key, w: width, h: height, alt: alt.to_owned(), crop, float, fx: Default::default(), ole: None }))
    }

    pub(super) fn in_story<T>(&mut self, name: &str, read: impl FnOnce(&mut Self) -> T) -> T {
        let prior = self.picture_story.replace(name.to_owned());
        let value = read(self);
        self.picture_story = prior;
        value
    }

    // Resolve only package-local embedded data. The diagnostics describe the
    // omitted picture without fetching or opening a linked resource.
    fn image_target<'a>(&self, pkg: &LazyPackage<'_>, rels: &'a Rels, doc: &mut Document, id: &str, linked: bool) -> Option<&'a str> {
        use document::{MissingPicture, MissingPictureReason as Reason};
        let rel = rels.by_id(id).filter(|rel| rel.kind() == "image");
        let (part, reason) = match rel {
            None => (id, Reason::MissingPart),
            Some(rel) if linked => (rel.target.as_str(), Reason::LinkOnly),
            Some(rel) if rel.external => (rel.target.as_str(), Reason::ExternalTarget),
            Some(rel) if !pkg.has(&rel.target) => (rel.target.as_str(), Reason::MissingPart),
            Some(rel) => return Some(&rel.target),
        };
        doc.missing_pictures.push(MissingPicture::new(part.to_owned(), self.picture_story.as_deref().unwrap_or(super::MAIN).to_owned(), reason));
        None
    }

    fn load_chart(&mut self, pkg: &mut LazyPackage<'_>, path: &str, (w, h): (f32, f32), palette: &[document::Rgb]) -> Option<Arc<Graphic>> {
        let name = pkg.canonical(path)?;
        if !self.charts.contains_key(&name) {
            if self.charts.len() >= 128 || pkg.has(&rels_path(&name)) {
                return None;
            }
            // A scatter chart may have both X and Y records for 100,000 cells.
            // Charge the full part before parsing, including rejected previews.
            let xml = pkg.read_limited(&name, 12 << 20).ok()??;
            self.linked_bytes = self.linked_bytes.checked_add(xml.len()).filter(|n| *n <= 48 << 20)?;
            let spec = Arc::new(chart::parse(&xml)?);
            self.use_file(&name);
            self.charts.insert(name.clone(), ChartFrames { spec, previews: HashMap::new() });
        }
        let frames = self.charts.get_mut(&name)?;
        let size = (w.to_bits(), h.to_bits());
        if let Some(graphic) = frames.previews.get(&size) {
            return Some(Arc::clone(graphic));
        }
        let cost = frames.spec.series.iter().map(|series| series.values.len()).sum::<usize>().max(64);
        self.chart_work = self.chart_work.checked_add(cost).filter(|work| *work <= 250_000)?;
        let graphic = Arc::new(Graphic {
            items: crate::chart_items(&frames.spec, palette, w, h),
            w,
            h,
            chart: Some(Arc::clone(&frames.spec)),
            ..Default::default()
        });
        frames.previews.insert(size, Arc::clone(&graphic));
        Some(graphic)
    }

    // A relation can remain after its picture has been deleted. Preserve
    // unknown package parts, but recognize conventional orphan image data
    // after every body record has been interpreted successfully.
    pub(super) fn known_unused_images(&mut self, pkg: &LazyPackage<'_>, rels: &Rels, types: Option<&opc::ContentTypes>) {
        let Some(types) = types else { return };
        for rel in rels.list.iter().filter(|r| r.kind() == "image" && !r.external) {
            let Some(name) = pkg.canonical(&rel.target) else { continue };
            let key = normalize(&name);
            if !key.starts_with("word/media/") || key[11..].contains('/') || pkg.has(&rels_path(&name)) {
                continue;
            }
            if matches!(types.of(&name), Some("image/png" | "image/jpeg" | "image/gif" | "image/bmp" | "image/tiff" | "image/x-emf" | "image/x-wmf"))
            {
                self.files.insert(key);
            }
        }
    }

    pub(super) fn known_unused_stories(&mut self, pkg: &mut LazyPackage<'_>, rels: &Rels) {
        for rel in rels.list.iter().filter(|r| matches!(r.kind(), "header" | "footer") && !r.external) {
            let Some(name) = pkg.canonical(&rel.target) else { continue };
            let key = normalize(&name);
            let Some(suffix) = key.strip_prefix("word/").and_then(|v| v.strip_prefix(rel.kind())).and_then(|v| v.strip_suffix(".xml")) else {
                continue;
            };
            if self.files.contains(&key) || suffix.is_empty() || !suffix.bytes().all(|c| c.is_ascii_digit()) || pkg.has(&rels_path(&name)) {
                continue;
            }
            let Ok(Some(data)) = pkg.read_limited(&name, 128 << 10) else { continue };
            let ns = xml_tree::Canonical::new(PREFIXES);
            let options = xml_tree::Options { doctype: xml_tree::Doctype::Reject, ..xml_tree::Options::canonical(&ns).strict() };
            let expected = if rel.kind() == "header" { "w:hdr" } else { "w:ftr" };
            if options.parse(&data).is_ok_and(|el| el.name == expected) {
                self.files.insert(key);
            }
        }
    }

    pub(super) fn load_image(&mut self, pkg: &mut LazyPackage<'_>, path: &str, doc: &mut Document) -> Option<String> {
        let name = pkg.canonical(path)?;
        if let Some(key) = self.images.get(&name) {
            return Some(key.clone());
        }
        let bytes = pkg.read_limited(path, MAX_IMAGE_BYTES).ok()??;
        if bytes.is_empty() {
            return None;
        }
        self.use_file(&name);
        // The file may have been replaced in the editor. Its numeric suffix
        // need not match its position among the surviving pictures.
        let filename = name.rsplit('/').next()?;
        if filename.len() > 120
            || filename.starts_with('.')
            || !filename.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
            || doc.media.contains_key(filename)
        {
            return None;
        }
        // Missing-picture diagnostics use the original part path even
        // when its extension does not identify the image format.
        let extension = filename.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default();
        let key = if matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "emf" | "wmf" | "tif" | "tiff" | "webp" | "svg" | "bin") {
            filename.to_owned()
        } else {
            let kind = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                "png"
            } else if bytes.starts_with(b"\xff\xd8\xff") {
                "jpg"
            } else if bytes.starts_with(b"GIF89a") || bytes.starts_with(b"GIF87a") {
                "gif"
            } else {
                "bin"
            };
            let key = format!("{filename}.{kind}");
            if key.len() > 120 || doc.media.contains_key(&key) {
                return None;
            }
            key
        };
        doc.media.insert(key.clone(), std::sync::Arc::new(bytes));
        doc.missing_pictures.media_parts.entry(key.clone()).or_insert_with(|| name.clone());
        self.images.insert(name, key.clone());
        Some(key)
    }

    pub(super) fn load_story(
        &mut self,
        pkg: &mut LazyPackage<'_>,
        rels: &Rels,
        doc: &mut Document,
        (kind, id): (PartKind, &str),
        remaining: &mut usize,
        review: &mut Review,
    ) -> Option<u32> {
        let rel = rels.by_id(id)?;
        let (rel_type, root) = match kind {
            PartKind::Header => ("header", "w:hdr"),
            PartKind::Footer => ("footer", "w:ftr"),
            _ => return None,
        };
        if rel.kind() != rel_type || rel.external {
            return None;
        }
        let name = pkg.canonical(&rel.target)?;
        if let Some(&id) = self.story_ids.get(&name) {
            return (doc.parts.get(&id)?.kind == kind).then_some(id);
        }
        let xml = pkg.read_limited(&name, 4 << 20).ok()??;
        let local_rels = pkg.rels(&name).ok()?;
        if local_rels.list.iter().any(|r| {
            !((r.kind() == "image" || matches!(r.kind(), "chart" | "header" | "footer") && !r.external)
                || (!r.external && matches!(r.ty.as_str(), ole::REL | ole::PACKAGE))
                || external_hyperlink(r)
                || super::chunks::relation(r))
        }) {
            return None;
        }
        if local_rels.list.iter().any(|r| matches!(r.kind(), "header" | "footer")) {
            // Nested header references have no owning body section. Only discard
            // conventional story parts reached through such invalid references.
            let mut pending = vec![local_rels.clone()];
            let mut examined = 0;
            while let Some(list) = pending.pop() {
                for r in list.list.iter().filter(|r| !r.external && matches!(r.kind(), "header" | "footer")) {
                    examined += 1;
                    if examined > 512 {
                        return None;
                    }
                    let Some(path) = pkg.canonical(&r.target) else { continue };
                    let key = normalize(&path);
                    let suffix = key.strip_prefix("word/")?.strip_prefix(r.kind())?.strip_suffix(".xml")?;
                    if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
                        return None;
                    }
                    if self.files.insert(key) && pkg.has(&rels_path(&path)) {
                        self.use_file(&rels_path(&path));
                        pending.push(pkg.rels(&path).ok()?);
                    }
                }
            }
        }
        self.in_band = true;
        let blocks = self.in_story(&name, |cache| {
            super::blocks(&xml, (1, root), remaining, review, &local_rels, &mut |picture| {
                if let Some(mark) = crate::watermark::read(picture) {
                    doc.settings.watermark.get_or_insert(mark);
                    return Some(Vec::new());
                }
                cache.objects(picture, pkg, &local_rels, doc)
            })
        });
        self.in_band = false;
        let blocks = blocks?;
        if blocks.root.name != root
            || !(document_attrs(&blocks.root) || super::controls::accepts_ignorable(&blocks.root))
            || blocks.root.elements().next().is_some()
        {
            return None;
        }
        let part_id = doc.try_add_part(kind, blocks.blocks).ok()?;
        super::chunks::mark_files(pkg, &local_rels, &mut self.files);
        self.use_file(&rels_path(&name));
        self.use_file(&name);
        doc.missing_pictures.part_names.insert(part_id, name.as_str().into());
        self.story_ids.insert(name, part_id);
        Some(part_id)
    }
}

pub(super) fn external_hyperlink(relation: &Rel) -> bool {
    (relation.external || relation.target_raw.is_empty())
        && relation.ty == "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink"
}

fn points(value: u32) -> Option<f32> {
    let value = value as f32 / 12700.;
    (1.0..=1584.).contains(&value).then_some(value)
}

fn only_child<'a>(parent: &'a El, name: &str) -> Option<&'a El> {
    let mut children = parent.elements();
    children.next().filter(|child| child.name == name && children.next().is_none())
}

fn shape_choice(node: &El) -> Option<(&El, &El)> {
    let mut children = node.elements();
    let choice = children.next()?;
    let fallback = children.next()?;
    if !node.attrs.is_empty()
        || !choice.is("mc:Choice")
        || choice.attrs.len() != 1
        || !matches!(choice.attr("Requires"), Some("wps" | "wpg" | "wpc"))
        || !fallback.is("mc:Fallback")
        || !fallback.attrs.is_empty()
        || children.next().is_some()
    {
        return None;
    }
    Some((only_child(choice, "w:drawing")?, only_child(fallback, "w:pict")?))
}

fn plain_properties(root: &El) -> Option<bool> {
    if !root.attrs.is_empty() {
        return None;
    }
    for child in root.elements() {
        match child.name.as_str() {
            "pic:cNvPr" => formatting::leaf(child, &["id", "name"])?,
            "pic:cNvPicPr" => formatting::leaf(child, &[])?,
            _ => return None,
        }
    }
    Some(true)
}

fn plain_transform(root: &El) -> Option<bool> {
    if !root.attrs.is_empty() {
        return None;
    }
    for child in root.elements() {
        match child.name.as_str() {
            "a:xfrm" if child.attrs.is_empty() => {
                for transform in child.elements() {
                    match transform.name.as_str() {
                        "a:off" => {
                            formatting::leaf(transform, &["x", "y"])?;
                            if transform.attr("x") != Some("0") || transform.attr("y") != Some("0") {
                                return None;
                            }
                        }
                        "a:ext" => formatting::leaf(transform, &["cx", "cy"])?,
                        _ => return None,
                    }
                }
            }
            "a:prstGeom" if child.attrs.len() == 1 && child.attr("prst") == Some("rect") => {
                if child.elements().next().is_some() {
                    formatting::leaf(only_child(child, "a:avLst")?, &[])?;
                }
            }
            _ => return None,
        }
    }
    Some(true)
}

pub(super) fn document_attrs(node: &El) -> bool {
    node.attrs.iter().all(|(name, value)| match name.as_str() {
        "w:conformance" => matches!(value.as_str(), "strict" | "transitional"),
        "mc:PreserveAttributes" => value == "mv:*" && node.attr("mc:Ignorable") == Some("mv"),
        "mc:Ignorable" => value.split_ascii_whitespace().all(|prefix| {
            matches!(prefix, "mv" | "w14" | "w15" | "wp14" | "w16du" | "w16" | "w16se" | "w16cid" | "w16cex" | "w16sdtdh" | "w16sdtfl")
        }),
        _ => false,
    })
}

impl Cache {
    pub(super) fn objects(&mut self, node: &El, pkg: &mut LazyPackage<'_>, rels: &Rels, doc: &mut Document) -> Option<Vec<InlineObject>> {
        if self.repair_lines.is_some() && repair::invalid_line(node) {
            drawing::Context { cache: self, pkg, rels, doc }.tick()?;
            *self.repair_lines.as_mut()? += 1;
            return Some(Vec::new());
        }
        if let Some(chosen) = chart_choice(node) {
            let mut context = drawing::Context { cache: self, pkg, rels, doc };
            return context.extended_chart(chosen, node);
        }
        if node.name == "w:contentPart"
            || (node.name == "mc:AlternateContent" && node.child("mc:Choice").is_some_and(|el| el.find("w14:contentPart").is_some()))
        {
            return drawing::Context { cache: self, pkg, rels, doc }.ink_story(node);
        }
        match node.name.as_str() {
            "w:drawing" => self.drawing_object(node, pkg, rels, doc),
            "w:object" => ole::read(node, self, pkg, rels, doc),
            "w:pict" if ole::signature(node) => ole::read(node, self, pkg, rels, doc),
            "w:pict" => vml::decode(node, &mut drawing::Context { cache: self, pkg, rels, doc }),
            "mc:AlternateContent" => {
                let (drawing, _) = shape_choice(node)?;
                self.drawing_object(drawing, pkg, rels, doc)
            }
            _ => None,
        }
    }

    fn drawing_object(&mut self, node: &El, pkg: &mut LazyPackage<'_>, rels: &Rels, doc: &mut Document) -> Option<Vec<InlineObject>> {
        if let Some(image) = self.image(node, pkg, rels, doc) {
            return Some(image.into_iter().collect());
        }
        let mut context = drawing::Context { cache: self, pkg, rels, doc };
        Some(context.frame(node)?.into_iter().collect())
    }

    pub(super) fn finish_drawing_chains(&mut self, doc: &mut Document) {
        if self.prune_shape_ids {
            prune_unreferenced_shape_ids(doc);
        }
        let mut last = None;
        let mut length = 0;
        for ((chain, seq), id) in std::mem::take(&mut self.drawing_chains) {
            if seq == 0 {
                last = Some((chain, 0u32, id));
                length = 1;
                continue;
            }
            if let Some((number, prev, prev_id)) = last
                && chain == number
                && seq == prev + 1
                && length < document::MAX_LINKED_BOXES
                && let Some(part) = doc.parts.get_mut(&prev_id)
            {
                part.body.next = Some(id);
                last = Some((chain, seq, id));
                length += 1;
            }
        }
    }
}

fn prune_unreferenced_shape_ids(doc: &mut Document) {
    fn collect(obj: &InlineObject, ids: &mut HashSet<u32>) {
        match obj {
            InlineObject::Shape { extra, .. } => ids.extend([extra.start, extra.end].into_iter().flatten().map(|end| end.shape_id)),
            InlineObject::Group { children, .. } => {
                for child in children {
                    collect(&child.obj, ids);
                }
            }
            _ => (),
        }
    }
    fn clear(obj: &mut InlineObject, ids: &HashSet<u32>) {
        match obj {
            InlineObject::Shape { extra, .. } if !ids.contains(&extra.id) => extra.id = 0,
            InlineObject::Group { children, .. } => {
                for child in children {
                    clear(&mut child.obj, ids);
                }
            }
            _ => (),
        }
    }
    let mut ids = HashSet::new();
    for block in doc.body.iter().chain(doc.parts.values().flat_map(|part| &part.blocks)) {
        document::walk::each_para(block, 0, &mut |p| {
            for obj in &p.objects {
                collect(obj, &mut ids);
            }
        });
    }
    for block in doc.body.iter_mut().chain(doc.parts.values_mut().flat_map(|part| &mut part.blocks)) {
        document::walk::each_para_mut(Arc::make_mut(block), 0, &mut |p| {
            for obj in &mut p.objects {
                clear(obj, &ids);
            }
        });
    }
}
