use super::{NAMESPACES, TEXT_MIME};
use crate::PackageWriter;
use document_reader::{
    Align, CharProps, Document, Rgb, SectionProps,
    para::{Float, ShapeKind, Wrap},
    props::{BorderStyle, Borders, LineSpacing, TabAlign, TextColor, Underline, VertAlign},
    section::{NumFormat, SectionStart},
};
use flow::{self as flow, Cell, FBlock, FTable, FlowOpts, Fmt, Img, Inline, Kind, Para, RevMark, Spacing};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};
use xml_tree::{El, Writer};

const OPTIONS: FlowOpts = FlowOpts {
    tracked: true,
    fields: true,
    notes: true,
    comments: true,
    boxes: true,
    chars: true,
    paras: true,
    cell_paragraph_margins: true,
    lists: true,
    highlights: false,
    numbering: true,
    numbered_headings: false,
};

pub(super) fn package(doc: &Document, mime: &str) -> Result<Vec<u8>, String> {
    let encoded = export(doc, false)?;
    let mut package = PackageWriter::new(mime);
    package.add("content.xml", "text/xml", encoded.content.as_bytes())?;
    package.add("styles.xml", "text/xml", encoded.styles.as_bytes())?;
    package.add("meta.xml", "text/xml", encoded.meta.as_bytes())?;
    for (path, name, bytes) in encoded.assets {
        package.add(&path, &name, &bytes)?;
    }
    package.finish()
}

pub(super) fn flat(doc: &Document) -> Result<Vec<u8>, String> {
    export(doc, true).map(|out| out.content.into_bytes())
}

struct Encoded {
    content: String,
    styles: String,
    meta: String,
    assets: Vec<(String, String, Arc<Vec<u8>>)>,
}

fn export(doc: &Document, flat: bool) -> Result<Encoded, String> {
    let document = flow::borrowed_flow(doc, OPTIONS);
    let mut encoder = Encoder {
        doc,
        flat,
        ranged: flow::ranged_anchors(&document.blocks),
        styles: Vec::new(),
        style_ids: HashMap::new(),
        sequence: 0,
        images: Vec::new(),
        image_paths: HashMap::new(),
        list_seq: 0,
        chart_seq: 0,
        list_ids: HashMap::new(),
        changes: BTreeMap::new(),
        change_seq: 0,
        forms: super::forms::FormWriter::default(),
        next_master: None,
    };
    let mut body = Writer::new();
    encoder.sections(&mut body, &document.blocks)?;
    let body = body.finish();
    let master = encoder.master_pages()?;
    let mut all_styles = Writer::new();
    encoder.default_styles(&mut all_styles);
    let defaults = all_styles.finish();
    let mut content = Writer::document();
    let mut styles = Writer::document();
    let mut meta = Writer::document();
    if flat {
        root(&mut content, "office:document", Some(TEXT_MIME));
        metadata(&mut content, doc, &document.meta);
        content.raw(&defaults);
        encoder.automatic_styles(&mut content, true);
        content.raw(&master);
    } else {
        root(&mut content, "office:document-content", None);
        encoder.automatic_styles(&mut content, false);
        root(&mut styles, "office:document-styles", None);
        styles.raw(&defaults);
        encoder.automatic_styles(&mut styles, true);
        styles.raw(&master);
        styles.close();
        root(&mut meta, "office:document-meta", None);
        metadata(&mut meta, doc, &document.meta);
        meta.close();
    }
    content.open("office:body", &[]);
    content.open("office:text", &[]);
    let mut user_fields = doc.custom_props.iter().filter(|field| field.odf_user_field).peekable();
    if user_fields.peek().is_some() {
        content.open("text:user-field-decls", &[]);
        for field in user_fields {
            content
                .tag("text:user-field-decl")
                .attr("text:name", &field.name)
                .attr("office:value-type", "string")
                .attr("office:string-value", &field.value)
                .empty();
        }
        content.close();
    }
    encoder.forms.write(&mut content);
    encoder.tracked(&mut content, doc.settings.track_changes);
    content.raw(&body);
    content.close();
    content.close();
    content.close();
    Ok(Encoded { content: content.finish(), styles: styles.finish(), meta: meta.finish(), assets: encoder.images })
}

pub(super) fn root(out: &mut Writer, name: &str, mime: Option<&str>) {
    let attrs: Vec<_> = NAMESPACES.iter().map(|(prefix, uri)| (format!("xmlns:{prefix}"), *uri)).collect();
    let mut tag = out.tag(name).attr("office:version", "1.3").attr_opt("office:mimetype", mime);
    for (attr, uri) in attrs {
        tag = tag.attr(&attr, uri);
    }
    tag.open();
}

fn metadata(out: &mut Writer, doc: &Document, props: &flow::Meta<&str>) {
    out.open("office:meta", &[]);
    out.leaf("meta:generator", &[], document_reader::APPLICATION_NAME);
    for (tag, content) in [
        ("dc:title", props.title),
        ("dc:subject", props.subject),
        ("dc:description", props.description),
        ("meta:initial-creator", props.author),
        ("dc:creator", doc.core.last_modified_by.as_str()),
        ("meta:creation-date", props.created),
        ("dc:date", doc.core.modified.as_str()),
    ] {
        if !content.is_empty() {
            out.leaf(tag, &[], content);
        }
    }
    for keyword in props.keywords.split(',').map(str::trim).filter(|val| !val.is_empty()) {
        out.leaf("meta:keyword", &[], keyword);
    }
    if doc.core.revision != 0 {
        out.tag("meta:editing-cycles").text(&doc.core.revision.to_string());
    }
    for property in doc.custom_props.iter().filter(|property| !property.odf_user_field) {
        out.tag("meta:user-defined").attr("meta:name", &property.name).attr("meta:value-type", "string").text(&property.value);
    }
    out.close();
}

type ChangeIdentity = (u8, String, String, Option<u32>);
type ChangeMarkup = (String, String);

struct Encoder<'a> {
    doc: &'a Document,
    flat: bool,
    ranged: HashSet<String>,
    styles: Vec<(String, String)>,
    style_ids: HashMap<String, String>,
    sequence: usize,
    images: Vec<(String, String, Arc<Vec<u8>>)>,
    image_paths: HashMap<(usize, String), String>,
    list_seq: usize,
    chart_seq: usize,
    list_ids: HashMap<u32, String>,
    changes: BTreeMap<ChangeIdentity, ChangeMarkup>,
    change_seq: usize,
    forms: super::forms::FormWriter,
    next_master: Option<(usize, Option<u32>)>,
}

impl Encoder<'_> {
    fn generated_style(&mut self, family: &str, parent: Option<&str>, children: String) -> Option<String> {
        if children.is_empty() {
            return parent.map(str::to_owned);
        }
        let key = format!("{family}\u{0}{}\u{0}{children}", parent.unwrap_or_default());
        if let Some(style) = self.style_ids.get(&key) {
            return Some(style.clone());
        }
        self.sequence += 1;
        let id = format!("SkafAuto{}", self.sequence);
        let mut xml = Writer::new();
        xml.tag("style:style").attr("style:name", &id).attr("style:family", family).attr_opt("style:parent-style-name", parent).open();
        xml.raw(&children);
        xml.close();
        self.styles.push((id.clone(), xml.finish()));
        self.style_ids.insert(key, id.clone());
        Some(id)
    }

    fn sections(&mut self, output: &mut Writer, blocks: &[FBlock]) -> Result<(), String> {
        let mut spans = Vec::new();
        let mut begin = 0;
        for (index, block) in blocks.iter().enumerate() {
            if let FBlock::Paragraph(para) = block
                && let Some(section) = para.section.as_deref()
            {
                spans.push((&blocks[begin..index + 1], section));
                begin = index + 1;
            }
        }
        spans.push((&blocks[begin..], &self.doc.last_section));
        for (index, (flow, section)) in spans.into_iter().enumerate() {
            if flow.is_empty() {
                continue;
            }
            let column_section = section.columns.count > 1 && section.start == SectionStart::Continuous;
            if column_section {
                output
                    .tag("text:section")
                    .attr("text:name", format!("Section{}", index + 1))
                    .attr("text:style-name", format!("SkafColumns{index}"))
                    .open();
            } else if index != 0 || section.page_num_start.is_some() {
                self.next_master = Some((index, section.page_num_start));
                if matches!(flow.first(), Some(FBlock::Grid(_))) {
                    self.paragraph(output, &Para::default(), 0)?;
                }
            }
            self.blocks(output, flow, 0)?;
            self.next_master = None;
            if column_section {
                output.close();
            }
        }
        Ok(())
    }

    fn blocks(&mut self, output: &mut Writer, blocks: &[FBlock], depth: usize) -> Result<(), String> {
        if depth > flow::MAX_DEPTH {
            return Ok(());
        }
        let mut at = 0;
        while let Some(block) = blocks.get(at) {
            if let Some((kind, code, wide)) = index_field(block) {
                let mut end = at + 1;
                if wide {
                    while end < blocks.len()
                        && !matches!(&blocks[end - 1], FBlock::Paragraph(p) if p.inlines.iter().any(|item| matches!(item, Inline::FieldEnd)))
                    {
                        end += 1;
                    }
                } else {
                    while matches!(blocks.get(end), Some(FBlock::Paragraph(p)) if p.extra.as_deref().and_then(|p| p.style.as_deref()).is_some_and(|style| style.starts_with("TOC") && style != "TOCHeading"))
                    {
                        end += 1;
                    }
                }
                self.index(output, &blocks[at..end], kind, &code, depth)?;
                at = end;
                continue;
            }
            match block {
                FBlock::Paragraph(para) if para.list.is_some() => {
                    let mut end = at + 1;
                    let id = para.list.map_or(0, |list| list.list);
                    while let Some(FBlock::Paragraph(para)) = blocks.get(end) {
                        if para.list.is_some_and(|list| list.list == id) || para.list.is_none() && para.item.is_some() {
                            end += 1;
                        } else {
                            break;
                        }
                    }
                    self.write_list(output, &blocks[at..end], depth)?;
                    at = end;
                    continue;
                }
                FBlock::Paragraph(para) if para.mark_del.is_some() => {
                    let mut end = at;
                    while let Some(FBlock::Paragraph(current)) = blocks.get(end) {
                        end += 1;
                        if current.mark_del.is_none() {
                            break;
                        }
                    }
                    self.paragraph_chain(output, &blocks[at..end], depth)?;
                    at = end;
                    continue;
                }
                FBlock::Paragraph(para) => self.paragraph(output, para, depth)?,
                FBlock::Grid(table) => self.table(output, table, depth + 1)?,
            }
            at += 1;
        }
        Ok(())
    }

    fn index(&mut self, out: &mut Writer, blocks: &[FBlock], kind: &str, code: &str, depth: usize) -> Result<(), String> {
        let levels = code
            .split_ascii_whitespace()
            .find_map(|word| word.trim_matches('"').strip_prefix("1-").and_then(|v| v.parse::<u8>().ok()))
            .unwrap_or(3)
            .clamp(1, 9);
        out.open(kind, &[]);
        match kind {
            "text:table-of-content" => out.tag("text:table-of-content-source").attr("text:outline-level", levels).empty(),
            "text:alphabetical-index" => out.empty("text:alphabetical-index-source", &[]),
            "text:bibliography" => out.empty("text:bibliography-source", &[]),
            _ => {}
        }
        out.open("text:index-body", &[]);
        for block in blocks {
            let FBlock::Paragraph(para) = block else {
                continue;
            };
            let mut para = para.clone();
            para.inlines.retain(|item| !matches!(item, Inline::Field { instr, .. } | Inline::FieldStart(instr) if instr == code));
            para.inlines.retain(|item| !matches!(item, Inline::FieldEnd));
            let title = para.extra.as_deref().and_then(|p| p.style.as_deref()) == Some("TOCHeading");
            if title {
                out.open("text:index-title", &[]);
            }
            if !para.inlines.is_empty() {
                self.paragraph(out, &para, depth)?;
            }
            if title {
                out.close();
            }
        }
        out.close();
        out.close();
        Ok(())
    }

    fn paragraph(&mut self, output: &mut Writer, para: &Para, depth: usize) -> Result<(), String> {
        self.open_paragraph(output, para);
        for inline in &para.inlines {
            self.inline(output, inline, depth)?;
        }
        output.close();
        Ok(())
    }

    fn paragraph_chain(&mut self, output: &mut Writer, blocks: &[FBlock], depth: usize) -> Result<(), String> {
        let Some(FBlock::Paragraph(first)) = blocks.first() else {
            return Ok(());
        };
        self.open_paragraph(output, first);
        for block in blocks {
            if let FBlock::Paragraph(para) = block {
                for inline in &para.inlines {
                    self.inline(output, inline, depth)?;
                }
                if let Some(mark) = para.mark_del.as_deref() {
                    let id = self.change_id(2, mark, "<text:p/><text:p/>");
                    output.tag("text:change").attr("text:change-id", id).empty();
                }
            }
        }
        output.close();
        Ok(())
    }

    fn open_paragraph(&mut self, output: &mut Writer, para: &Para) {
        let parent = para.extra.as_deref().and_then(|props| props.style.as_deref()).map(str::to_owned).or_else(|| match para.kind {
            Kind::Code => Some("Code".into()),
            Kind::Title => Some("Title".into()),
            Kind::Quote => Some("Quotations".into()),
            Kind::Rule => Some("HorizontalLine".into()),
            Kind::Heading(level) => Some(format!("Heading{level}")),
            _ => None,
        });
        let properties = paragraph_properties(para);
        let style = if let Some((index, start)) = self.next_master.take() {
            self.sequence += 1;
            let id = format!("SkafAuto{}", self.sequence);
            let mut xml = Writer::new();
            xml.tag("style:style")
                .attr("style:name", &id)
                .attr("style:family", "paragraph")
                .attr_opt("style:parent-style-name", parent.as_deref())
                .attr("style:master-page-name", master_name(index))
                .open();
            let mut properties = xml_tree::parse(properties.as_bytes()).unwrap_or_else(|_| El::new("style:paragraph-properties"));
            if index != 0 {
                properties.set_attr("fo:break-before", "page");
            }
            if let Some(start) = start {
                properties.set_attr("style:page-number", start);
            }
            xml.tree(&properties);
            xml.close();
            self.styles.push((id.clone(), xml.finish()));
            Some(id)
        } else {
            self.generated_style("paragraph", parent.as_deref(), properties)
        };
        let tag = if matches!(para.kind, Kind::Heading(_)) { "text:h" } else { "text:p" };
        let mut open = output.tag(tag).attr_opt("text:style-name", style.as_deref());
        if let Kind::Heading(level) = para.kind {
            open = open.attr("text:outline-level", level);
        }
        open.open();
    }

    fn inline(&mut self, out: &mut Writer, inline: &Inline, depth: usize) -> Result<(), String> {
        match inline {
            Inline::Text(text, format) => self.formatted_text(out, text, format),
            Inline::Anchor(name) => {
                out.empty(if self.ranged.contains(name) { "text:bookmark-start" } else { "text:bookmark" }, &[("text:name", name)])
            }
            Inline::AnchorEnd(name) if self.ranged.contains(name) => out.empty("text:bookmark-end", &[("text:name", name)]),
            Inline::Image(image) => self.picture(out, image)?,
            Inline::Shape { kind, w, h, float, blocks, look, link, .. } => {
                let linked = begin_link(out, link.as_deref(), "draw:a");
                let frame = if blocks.is_empty() {
                    match kind {
                        ShapeKind::Ellipse => "draw:ellipse",
                        ShapeKind::Line => "draw:line",
                        _ => "draw:rect",
                    }
                } else {
                    "draw:frame"
                };
                let style = look.fill.as_ref().and_then(|fill| match fill {
                    document_reader::fill::Fill::Flat(document_reader::wordart::ColorOpacity { color, .. }) => Some(*color),
                    _ => None,
                });
                let mut attrs = out
                    .tag(frame)
                    .attr("svg:width", pt(*w))
                    .attr("svg:height", pt(*h))
                    .attr("text:anchor-type", anchor(float.as_deref()))
                    .attr_opt("text:anchor-page-number", page_anchor(float.as_deref()))
                    .attr_opt("draw:fill-color", style.map(rgb))
                    .attr_opt("svg:stroke-color", look.line.map(|(color, _)| rgb(color)))
                    .attr_opt("svg:stroke-width", look.line.map(|(_, width)| pt(width)));
                if let Some(float) = float {
                    attrs = attrs.attr("svg:x", pt(float.x)).attr("svg:y", pt(float.y));
                }
                if let Some(chain) = &look.chain {
                    attrs = attrs.attr("draw:name", chain.name());
                }
                if blocks.is_empty() {
                    attrs.empty();
                } else {
                    attrs.open();
                    out.tag("draw:text-box").attr_opt("draw:chain-next-name", look.chain.as_deref().and_then(|ch| ch.next())).open();
                    self.blocks(out, blocks, depth + 1)?;
                    out.close();
                    out.close();
                }
                if linked {
                    out.close();
                }
            }
            Inline::Group { w, h, float, members, link } if depth <= flow::MAX_GROUP_DEPTH => {
                let linked = begin_link(out, link.as_deref(), "draw:a");
                out.tag("draw:g")
                    .attr("svg:width", pt(*w))
                    .attr("svg:height", pt(*h))
                    .attr("text:anchor-type", anchor(float.as_deref()))
                    .attr_opt("text:anchor-page-number", page_anchor(float.as_deref()))
                    .open();
                for member in members {
                    let linked = begin_link(out, member.link.as_deref(), "draw:a");
                    out.tag("draw:g").attr("svg:x", pt(member.x)).attr("svg:y", pt(member.y)).open();
                    self.inline(out, &member.inline, depth + 1)?;
                    out.close();
                    if linked {
                        out.close();
                    }
                }
                out.close();
                if linked {
                    out.close();
                }
            }
            Inline::Equation { linear, display } => {
                out.open("draw:frame", &[("text:anchor-type", "as-char")]);
                out.open("draw:object", &[]);
                out.raw(&equations::mathml::linear_to_mathml(linear, *display));
                out.close();
                out.close();
            }
            Inline::Ruby { base, ruby, fmt } => {
                out.open("text:ruby", &[]);
                out.open("text:ruby-base", &[]);
                self.formatted_text(out, base, fmt);
                out.close();
                out.open("text:ruby-text", &[]);
                characters(out, ruby);
                out.close();
                out.close();
            }
            Inline::Field { instr, .. } if instr.starts_with("XE ") => {
                if let Some(text) = instr.strip_prefix("XE ").and_then(|rest| rest.strip_prefix('"')).and_then(|rest| rest.split('"').next()) {
                    out.empty("text:alphabetical-index-mark", &[("text:string-value", text)]);
                }
            }
            Inline::Field { instr, result, .. } if instr.starts_with("CITATION ") => {
                let tag = instr.split_ascii_whitespace().nth(1).unwrap_or_default();
                let source = self.doc.sources.iter().find(|s| s.tag == tag);
                out.tag("text:bibliography-mark")
                    .attr("text:identifier", tag)
                    .attr("text:bibliography-type", "book")
                    .attr_opt("text:title", source.map(|source| &source.title))
                    .attr_opt("text:author", source.map(|source| &source.author))
                    .attr_opt("text:year", source.map(|source| &source.year))
                    .text(result);
            }
            Inline::Field { instr, result, fmt, locked } => {
                let mut words = instr.split_ascii_whitespace();
                let name = words.next().unwrap_or_default();
                let tag = match name.to_ascii_uppercase().as_str() {
                    "PAGE" => "text:page-number",
                    "NUMPAGES" => "text:page-count",
                    "DATE" => "text:date",
                    "TIME" => "text:time",
                    "TITLE" => "text:title",
                    "AUTHOR" => "text:author-name",
                    "SUBJECT" => "text:subject",
                    "CREATEDATE" => "text:creation-date",
                    "SEQ" => "text:sequence",
                    "REF" | "PAGEREF" => "text:bookmark-ref",
                    _ => "",
                };
                if tag.is_empty() {
                    if !flow::shows_nothing(instr) {
                        self.formatted_text(out, result, fmt);
                    }
                } else {
                    let mut element = out.tag(tag).attr_opt("text:fixed", locked.then_some("true"));
                    if tag == "text:sequence" {
                        element = element.attr_opt("text:name", words.next());
                    }
                    if tag == "text:bookmark-ref" {
                        element = element.attr_opt("text:ref-name", words.next());
                    }
                    element.open();
                    self.formatted_text(out, result, fmt);
                    out.close();
                }
            }
            Inline::Note { endnote, custom, blocks, .. } => {
                out.open("text:note", &[("text:note-class", if *endnote { "endnote" } else { "footnote" })]);
                out.tag("text:note-citation").attr_opt("text:label", (!custom.is_empty()).then_some(custom)).text(if custom.is_empty() {
                    "1"
                } else {
                    custom
                });
                out.open("text:note-body", &[]);
                self.blocks(out, blocks, depth + 1)?;
                out.close();
                out.close();
            }
            Inline::Comment { id, comment } => {
                let name = format!("c{id}");
                out.tag("office:annotation").attr("office:name", name).attr_opt("loext:resolved", comment.resolved.then_some("true")).open();
                out.leaf("dc:creator", &[], &comment.author);
                out.leaf("dc:date", &[], &comment.date);
                if !comment.initials.is_empty() {
                    out.leaf("meta:creator-initials", &[], &comment.initials);
                }
                self.blocks(out, &comment.blocks, depth + 1)?;
                out.close();
            }
            Inline::CommentEnd(id) => out.tag("office:annotation-end").attr("office:name", format!("c{id}")).empty(),
            Inline::Control { control, text, .. } => self.forms.anchor(out, control, text),
            Inline::Chart(chart) => {
                self.chart_seq += 1;
                out.tag("draw:frame")
                    .attr("draw:name", format!("Chart{}", self.chart_seq))
                    .attr("svg:width", pt(chart.w))
                    .attr("svg:height", pt(chart.h))
                    .attr("text:anchor-type", anchor(chart.float.as_deref()))
                    .attr_opt("text:anchor-page-number", page_anchor(chart.float.as_deref()))
                    .open();
                if self.flat {
                    out.open("draw:object", &[]);
                    out.raw(&super::charts::serialize(&chart.spec, false));
                    out.close();
                } else {
                    let base = format!("Chart{}", self.chart_seq);
                    out.tag("draw:object").attr("xlink:href", format!("./{base}")).attr("xlink:type", "simple").empty();
                    let data = super::charts::serialize(&chart.spec, true).into_bytes();
                    self.images.push((format!("{base}/content.xml"), "text/xml".into(), Arc::new(data)));
                }
                if !chart.alt.is_empty() {
                    out.leaf("svg:desc", &[], &chart.alt);
                }
                out.close();
            }
            Inline::Figure(alt) => characters(out, alt),
            _ => {}
        }
        Ok(())
    }

    fn formatted_text(&mut self, out: &mut Writer, text: &str, format: &Fmt) {
        let rendered = flow::with_char_style(&self.doc.styles, format);
        let format = rendered.as_ref().unwrap_or(format);
        let properties = flow::char_props(format);
        let xml = character_properties(&properties);
        let span = self.generated_style("text", None, xml);
        let linked = begin_link(out, format.link.as_deref(), "text:a");
        if let Some(mark) = format.del.as_ref() {
            let mut removed = Writer::new();
            removed.open("text:p", &[]);
            let inserted = format.ins.as_ref().map(|mark| self.change_id(0, mark, ""));
            if let Some(id) = &inserted {
                removed.empty("text:change-start", &[("text:change-id", id)]);
            }
            characters(&mut removed, text);
            if let Some(id) = &inserted {
                removed.empty("text:change-end", &[("text:change-id", id)]);
            }
            removed.close();
            let id = self.change_id(1, mark, &removed.finish());
            out.tag("text:change").attr("text:change-id", id).empty();
        } else {
            let change = format.ins.as_ref().map(|mark| self.change_id(0, mark, ""));
            if let Some(id) = &change {
                out.empty("text:change-start", &[("text:change-id", id)]);
            }
            if let Some(id) = &span {
                out.open("text:span", &[("text:style-name", id)]);
            }
            characters(out, text);
            if span.is_some() {
                out.close();
            }
            if let Some(id) = &change {
                out.empty("text:change-end", &[("text:change-id", id)]);
            }
        }
        if linked {
            out.close();
        }
    }

    fn change_id(&mut self, kind: u8, mark: &RevMark, text: &str) -> String {
        let part = if kind == 0 { mark.id } else { Some(self.change_seq as u32) };
        let key = (kind, mark.author.clone(), mark.date.clone(), part);
        let (id, source) = self.changes.entry(key).or_insert_with(|| {
            self.change_seq += 1;
            (format!("change{}", self.change_seq), String::new())
        });
        source.push_str(text);
        id.clone()
    }

    fn tracked(&self, out: &mut Writer, record: bool) {
        if self.changes.is_empty() && !record {
            return;
        }
        out.open("text:tracked-changes", &[("text:track-changes", if record { "true" } else { "false" })]);
        for ((kind, author, date, _), (id, text)) in &self.changes {
            out.open("text:changed-region", &[("text:id", id)]);
            out.open(if *kind != 0 { "text:deletion" } else { "text:insertion" }, &[]);
            out.open("office:change-info", &[]);
            out.leaf("dc:creator", &[], author);
            out.leaf("dc:date", &[], date);
            out.close();
            if *kind != 0 {
                out.raw(text);
            }
            out.close();
            out.close();
        }
        out.close();
    }

    fn picture(&mut self, out: &mut Writer, image: &Img) -> Result<(), String> {
        let linked = begin_link(out, image.link.as_deref(), "draw:a");
        let mut frame = out
            .tag("draw:frame")
            .attr("svg:width", pt(image.w))
            .attr("svg:height", pt(image.h))
            .attr("text:anchor-type", anchor(image.float.as_deref()))
            .attr_opt("text:anchor-page-number", page_anchor(image.float.as_deref()));
        if let Some(float) = &image.float {
            frame = frame.attr("svg:x", pt(float.x)).attr("svg:y", pt(float.y));
        }
        frame.open();
        if let Some(object) = &image.object
            && !self.flat
        {
            let base = format!("Object {}/", self.images.len() + 1);
            out.tag(if object.ole { "draw:object-ole" } else { "draw:object" })
                .attr("xlink:href", format!("./{}", base.trim_end_matches('/')))
                .attr("xlink:type", "simple")
                .empty();
            for (path, data) in object.files.iter().take(flow::odf_object::MAX_FILES) {
                if path.split('/').any(|segment| segment.is_empty() || matches!(segment, "." | "..")) || path.contains(['\\', ':', '\0']) {
                    continue;
                }
                let mime = if path.ends_with(".xml") { "text/xml" } else { "application/octet-stream" };
                self.images.push((format!("{base}{path}"), mime.into(), Arc::clone(data)));
            }
        }
        if self.flat {
            out.open("draw:image", &[]);
            out.leaf("office:binary-data", &[], &flow::base64_encode(&image.data));
            out.close();
        } else {
            let ext = image.ext.as_str();
            let ext = if !ext.is_empty() && ext.len() <= 8 && ext.bytes().all(|b| b.is_ascii_alphanumeric()) { ext } else { "bin" };
            let key = (Arc::as_ptr(&image.data) as usize, ext.to_owned());
            let path = self.image_paths.entry(key).or_insert_with(|| {
                let path = format!("Pictures/image{}.{}", self.images.len() + 1, ext);
                self.images.push((path.clone(), flow::mime_of(ext).into(), Arc::clone(&image.data)));
                path
            });
            out.tag("draw:image").attr("xlink:href", path.as_str()).attr("xlink:type", "simple").attr("xlink:show", "embed").empty();
        }
        if !image.alt.is_empty() {
            out.leaf("svg:desc", &[], &image.alt);
        }
        out.close();
        if linked {
            out.close();
        }
        Ok(())
    }

    fn table(&mut self, out: &mut Writer, table: &FTable, depth: usize) -> Result<(), String> {
        out.open("table:table", &[]);
        for width in &table.widths {
            let mut properties = Writer::new();
            properties.tag("style:table-column-properties").attr("style:column-width", pt(*width)).empty();
            let style = self.generated_style("table-column", None, properties.finish());
            out.tag("table:table-column").attr_opt("table:style-name", style.as_deref()).empty();
        }
        let headers = table.extra.as_deref().map_or(0, |extra| extra.header_rows).min(table.rows.len());
        for (index, row) in table.rows.iter().enumerate() {
            if index == 0 && headers != 0 {
                out.open("table:table-header-rows", &[]);
            }
            out.open("table:table-row", &[]);
            for cell in row {
                self.cell(out, cell, depth)?;
            }
            out.close();
            if index + 1 == headers {
                out.close();
            }
        }
        out.close();
        Ok(())
    }

    fn cell(&mut self, out: &mut Writer, cell: &Cell, depth: usize) -> Result<(), String> {
        let tag = if cell.covered { "table:covered-table-cell" } else { "table:table-cell" };
        let style = if cell.shading.is_some() || cell.borders.is_some() || cell.margins.is_some() || cell.valign.is_some() {
            let mut attrs = El::new("style:table-cell-properties");
            apply_border(&mut attrs, cell.borders);
            attrs = attrs.with_optional("fo:background-color", cell.shading.map(rgb));
            if let Some(margins) = cell.margins {
                for (side, width) in [
                    ("fo:padding-top", margins[0]),
                    ("fo:padding-left", margins[1]),
                    ("fo:padding-bottom", margins[2]),
                    ("fo:padding-right", margins[3]),
                ] {
                    attrs.set_attr(side, pt(width));
                }
            }
            if let Some(valign) = cell.valign {
                let value = match valign {
                    document_reader::props::VAlign::Top => "top",
                    document_reader::props::VAlign::Center => "middle",
                    document_reader::props::VAlign::Bottom => "bottom",
                };
                attrs.set_attr("style:vertical-align", value);
            }
            self.generated_style("table-cell", None, attrs.to_xml())
        } else {
            None
        };
        out.tag(tag)
            .attr_opt("table:style-name", style.as_deref())
            .attr_opt("table:number-columns-spanned", (cell.colspan > 1 && !cell.covered).then_some(cell.colspan))
            .attr_opt("table:number-rows-spanned", (cell.rowspan > 1 && !cell.covered).then_some(cell.rowspan))
            .open();
        self.blocks(out, &cell.blocks, depth)?;
        out.close();
        if !cell.covered {
            for _ in 1..cell.colspan.clamp(1, 63) {
                out.empty("table:covered-table-cell", &[]);
            }
        }
        Ok(())
    }

    fn write_list(&mut self, out: &mut Writer, blocks: &[FBlock], depth: usize) -> Result<(), String> {
        let mut styles = [None; 9];
        for block in blocks {
            if let FBlock::Paragraph(para) = block
                && let Some(list) = para.list
            {
                styles[usize::from(list.level.min(8))].get_or_insert(list);
            }
        }
        let fallback = styles.iter().find_map(|x| *x).unwrap_or_default();
        let mut style = Writer::new();
        self.list_seq += 1;
        let list_style = format!("SkafList{}", self.list_seq);
        style.open("text:list-style", &[("style:name", &list_style)]);
        for (index, current) in styles.into_iter().enumerate() {
            let current = current.unwrap_or(fallback);
            let level = index + 1;
            if current.ordered {
                let label = current.label;
                let format = match label.map(|label| label.format) {
                    Some(NumFormat::LowerLetter) => "a",
                    Some(NumFormat::UpperLetter) => "A",
                    Some(NumFormat::LowerRoman) => "i",
                    Some(NumFormat::UpperRoman) => "I",
                    _ => "1",
                };
                style
                    .tag("text:list-level-style-number")
                    .attr("text:level", level)
                    .attr("style:num-format", format)
                    .attr("text:start-value", current.start)
                    .attr_opt("style:num-prefix", label.as_ref().map(|label| label.prefix.as_str()))
                    .attr("style:num-suffix", label.as_ref().map(|label| label.suffix.as_str()).unwrap_or("."))
                    .attr_opt("text:display-levels", label.map(|label| label.shown))
                    .empty();
            } else {
                let bullet = current.label.and_then(|label| label.bullet()).unwrap_or_else(|| document_reader::numbering::default_bullet(index));
                style.tag("text:list-level-style-bullet").attr("text:level", level).attr("text:bullet-char", bullet).empty();
            }
        }
        style.close();
        self.styles.push((list_style.clone(), style.finish()));
        let current = format!("list{}", self.list_seq);
        let prior = if fallback.list != 0 { self.list_ids.insert(fallback.list, current.clone()) } else { None };
        let offset = blocks
            .iter()
            .find_map(|block| if let FBlock::Paragraph(para) = block { para.list.map(|item| item.level.min(8)) } else { None })
            .unwrap_or(0);
        #[derive(Clone, Copy)]
        enum Position {
            BetweenItems(u8),
            InItem(u8),
        }

        impl Position {
            fn depth(self) -> u8 {
                match self {
                    Self::BetweenItems(depth) | Self::InItem(depth) => depth,
                }
            }

            fn close_item(&mut self, out: &mut Writer) {
                if let Self::InItem(depth) = *self {
                    out.close();
                    *self = Self::BetweenItems(depth);
                }
            }

            fn open_item(&mut self, out: &mut Writer) {
                if let Self::BetweenItems(depth) = *self {
                    out.open("text:list-item", &[]);
                    *self = Self::InItem(depth);
                }
            }
        }

        let mut position = Position::BetweenItems(0);
        out.tag("text:list").attr("text:style-name", &list_style).attr("xml:id", current).attr_opt("text:continue-list", prior.as_deref()).open();
        for block in blocks {
            let FBlock::Paragraph(para) = block else {
                continue;
            };
            let target = para.list.map(|score| score.level).or(para.item).unwrap_or(0).min(8).saturating_sub(offset);
            while target < position.depth() {
                position.close_item(out);
                out.close();
                position = Position::InItem(position.depth() - 1);
            }
            while target > position.depth() {
                position.open_item(out);
                out.open("text:list", &[("text:style-name", &list_style)]);
                position = Position::BetweenItems(position.depth() + 1);
            }
            if para.list.is_some() {
                position.close_item(out);
            }
            position.open_item(out);
            self.paragraph(out, para, depth)?;
        }
        position.close_item(out);
        for _ in 0..position.depth() {
            out.close();
            out.close();
        }
        out.close();
        Ok(())
    }

    fn default_styles(&self, out: &mut Writer) {
        out.open("office:styles", &[]);
        out.open("style:default-style", &[("style:family", "paragraph")]);
        let resolved = self.doc.styles.resolve_char(None, &CharProps::default());
        let props = CharProps {
            font: Some(resolved.font),
            font_cs: Some(resolved.font_cs),
            size: Some(resolved.size),
            ..self.doc.styles.default_chr.clone()
        };
        out.raw(&character_properties(&props));
        out.close();
        for style in &self.doc.styles.styles {
            let family = match style.kind {
                document_reader::StyleKind::Paragraph => "paragraph",
                document_reader::StyleKind::Character => "text",
                _ => continue,
            };
            out.tag("style:style")
                .attr("style:name", &style.id)
                .attr("style:family", family)
                .attr("style:display-name", &style.name)
                .attr_opt("style:parent-style-name", style.based_on.as_deref())
                .open();
            out.raw(&character_properties(&style.chr));
            let props = &style.para;
            let para = Para {
                align: props.align,
                rtl: props.bidi == Some(true),
                page_break: props.page_break_before == Some(true),
                keep_next: props.keep_next == Some(true),
                borders: props.borders,
                extra: Some(Box::new(props.clone())),
                spacing: Spacing {
                    before: props.space_before,
                    after: props.space_after,
                    line: props.line_spacing,
                    left: props.indent_left,
                    right: props.indent_right,
                    first: props.indent_first,
                    ..Spacing::default()
                },
                ..Para::default()
            };
            out.raw(&paragraph_properties(&para));
            out.close();
        }
        out.close();
    }

    fn automatic_styles(&self, out: &mut Writer, pages: bool) {
        out.open("office:automatic-styles", &[]);
        for (_, style) in &self.styles {
            out.raw(style);
        }
        for (index, (_, section)) in self.doc.sections().into_iter().enumerate() {
            if section.columns.count > 1 && section.start == SectionStart::Continuous {
                out.tag("style:style").attr("style:name", format!("SkafColumns{index}")).attr("style:family", "section").open();
                out.open("style:section-properties", &[]);
                write_columns(out, section);
                out.close();
                out.close();
            } else if pages {
                write_page_layout(out, index, section);
            }
        }
        out.close();
    }

    fn master_pages(&mut self) -> Result<String, String> {
        let mut output = Writer::new();
        output.open("office:master-styles", &[]);
        for (index, (_, section)) in self.doc.sections().into_iter().enumerate() {
            if section.columns.count > 1 && section.start == SectionStart::Continuous {
                continue;
            }
            output.tag("style:master-page").attr("style:name", master_name(index)).attr("style:page-layout-name", format!("SkafPage{index}")).open();
            for (tag, id) in [
                ("style:header", section.headers.default),
                ("style:header-left", section.headers.even),
                ("style:header-first", section.headers.first),
                ("style:footer", section.footers.default),
                ("style:footer-left", section.footers.even),
                ("style:footer-first", section.footers.first),
            ] {
                if let Some(part) = id.and_then(|id| self.doc.parts.get(&id)) {
                    output.open(tag, &[]);
                    self.blocks(&mut output, &flow::part_flow(self.doc, &part.blocks, OPTIONS), 0)?;
                    output.close();
                }
            }
            output.close();
        }
        output.close();
        Ok(output.finish())
    }
}

fn master_name(index: usize) -> String {
    if index == 0 { "Standard".into() } else { format!("SkafMaster{index}") }
}

fn write_columns(out: &mut Writer, section: &SectionProps) {
    out.tag("style:columns").attr("fo:column-count", section.columns.count).attr("fo:column-gap", pt(section.columns.space)).open();
    if section.columns.separator {
        out.empty("style:column-sep", &[("style:width", "0.5pt")]);
    }
    out.close();
}

fn write_page_layout(out: &mut Writer, index: usize, section: &SectionProps) {
    out.tag("style:page-layout").attr("style:name", format!("SkafPage{index}")).open();
    let header = section.headers.default.is_some() || section.headers.first.is_some() || section.headers.even.is_some();
    let footer = section.footers.default.is_some() || section.footers.first.is_some() || section.footers.even.is_some();
    out.tag("style:page-layout-properties")
        .attr("fo:page-width", pt(section.page_w))
        .attr("fo:page-height", pt(section.page_h))
        .attr("fo:margin-left", pt(section.margin_left))
        .attr("fo:margin-right", pt(section.margin_right))
        .attr("fo:margin-top", pt(if header { section.header } else { section.margin_top.abs() }))
        .attr("fo:margin-bottom", pt(if footer { section.footer } else { section.margin_bottom.abs() }))
        .attr_opt("style:print-orientation", section.landscape.then_some("landscape"))
        .open();
    if section.columns.count > 1 {
        write_columns(out, section);
    }
    out.close();
    if header {
        out.open("style:header-style", &[]);
        out.tag("style:header-footer-properties")
            .attr("fo:margin-bottom", pt(section.header_gap))
            .attr("fo:min-height", pt((section.margin_top.abs() - section.header - section.header_gap).max(0.)))
            .empty();
        out.close();
    }
    if footer {
        out.open("style:footer-style", &[]);
        out.tag("style:header-footer-properties")
            .attr("fo:margin-top", pt(section.footer_gap))
            .attr("fo:min-height", pt((section.margin_bottom.abs() - section.footer - section.footer_gap).max(0.)))
            .empty();
        out.close();
    }
    out.close();
}

fn characters(out: &mut Writer, text: &str) {
    let mut literal_start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if !matches!(ch, ' ' | '\n' | '\t' | '\r') {
            continue;
        }
        out.text(&text[literal_start..index]);
        literal_start = index + ch.len_utf8();
        match ch {
            ' ' => {
                let mut count = 1;
                while chars.peek().is_some_and(|&(_, ch)| ch == ' ') {
                    chars.next();
                    count += 1;
                }
                literal_start = index + count;
                out.tag("text:s").attr_opt("text:c", (count > 1).then_some(count)).empty();
            }
            '\t' => out.empty("text:tab", &[]),
            '\n' => out.empty("text:line-break", &[]),
            _ => {}
        }
    }
    out.text(&text[literal_start..]);
}

fn begin_link(out: &mut Writer, href: Option<&str>, tag: &str) -> bool {
    if let Some(href) = href.filter(|href| document_reader::link::is_safe_href(href)) {
        out.open(tag, &[("xlink:href", href), ("xlink:type", "simple")]);
        return true;
    }
    false
}

fn page_anchor(float: Option<&Float>) -> Option<u32> {
    float.map(|f| f.page).filter(|n| *n != 0)
}

fn anchor(float: Option<&Float>) -> &'static str {
    if page_anchor(float).is_some()
        || float.is_some_and(|f| {
            f.wrap != Wrap::Inline && f.h_rel == document_reader::para::Anchor::Page && f.v_rel == document_reader::para::Anchor::Page
        })
    {
        return "page";
    }

    if float.is_some_and(|placement| placement.wrap != Wrap::Inline) { "paragraph" } else { "as-char" }
}

fn pt(value: f32) -> String {
    let fixed = format!("{:.2}", if value.is_finite() { value } else { 0. });
    format!("{}pt", fixed.trim_end_matches('0').trim_end_matches('.'))
}

fn rgb(value: Rgb) -> String {
    format!("#{}", value.hex())
}

trait OptionalAttribute {
    fn with_optional(self, name: &str, value: Option<impl ToString>) -> Self;
}
impl OptionalAttribute for El {
    fn with_optional(mut self, name: &str, value: Option<impl ToString>) -> Self {
        if let Some(value) = value {
            self.set_attr(name, value);
        }
        self
    }
}

fn character_properties(props: &CharProps) -> String {
    let enabled = |option: Option<bool>, on, off| option.map(|yes| if yes { on } else { off });
    let color = match props.color {
        Some(TextColor(Some(value))) => Some(rgb(value)),
        _ => None,
    };
    let language = props.lang.as_deref().map(|lang| lang.split_once('-').map_or((lang, None), |(lang, country)| (lang, Some(country))));
    let font = El::new("style:text-properties")
        .with_optional("fo:language", language.map(|(lang, _)| lang))
        .with_optional("fo:country", language.and_then(|(_, country)| country))
        .with_optional("fo:font-family", props.font.as_deref())
        .with_optional("style:font-family-complex", props.font_cs.as_deref())
        .with_optional("style:font-family-asian", props.font_ea.as_deref())
        .with_optional("fo:font-size", props.size.map(pt))
        .with_optional("style:font-size-complex", props.size_cs.map(pt))
        .with_optional("fo:font-weight", enabled(props.bold, "bold", "normal"))
        .with_optional("style:font-weight-complex", enabled(props.bold_cs, "bold", "normal"))
        .with_optional("fo:font-style", enabled(props.italic, "italic", "normal"))
        .with_optional("style:font-style-complex", enabled(props.italic_cs, "italic", "normal"))
        .with_optional("style:text-underline-style", props.underline.map(|value| if value == Underline::None { "none" } else { "solid" }))
        .with_optional("style:text-underline-type", (props.underline == Some(Underline::Double)).then_some("double"))
        .with_optional("style:text-underline-color", props.underline_color.map(rgb))
        .with_optional("style:text-line-through-style", enabled(props.strike.or(props.double_strike), "solid", "none"))
        .with_optional("style:text-line-through-type", enabled(props.double_strike, "double", "single"))
        .with_optional("fo:background-color", props.shading.map(rgb))
        .with_optional("fo:color", color)
        .with_optional("fo:text-transform", enabled(props.caps, "uppercase", "none"))
        .with_optional("fo:font-variant", enabled(props.small_caps, "small-caps", "normal"))
        .with_optional("text:display", enabled(props.hidden, "none", "true"))
        .with_optional("fo:letter-spacing", props.spacing.map(pt))
        .with_optional("style:text-scale", props.scale.filter(|n| n.is_finite()).map(|pct| format!("{pct}%")))
        .with_optional(
            "style:text-position",
            props.vert_align.map(|value| match value {
                VertAlign::Superscript => "super 58%",
                VertAlign::Subscript => "sub 58%",
                VertAlign::Baseline => "0% 100%",
            }),
        );
    if font.attrs.is_empty() { String::new() } else { font.to_xml() }
}

fn paragraph_properties(para: &Para) -> String {
    let style = para.extra.as_deref();
    let mut properties = El::new("style:paragraph-properties")
        .with_optional(
            "fo:text-align",
            para.align.map(|value| match value {
                Align::Left => "start",
                Align::Right => "end",
                Align::Center => "center",
                _ => "justify",
            }),
        )
        .with_optional("fo:break-before", para.page_break.then_some("page"))
        .with_optional("fo:keep-with-next", para.keep_next.then_some("always"))
        .with_optional("style:writing-mode", para.rtl.then_some("rl-tb"))
        .with_optional("fo:margin-top", para.spacing.before.map(pt))
        .with_optional("fo:margin-bottom", para.spacing.after.map(pt))
        .with_optional("fo:margin-left", para.spacing.left.map(pt))
        .with_optional("fo:margin-right", para.spacing.right.map(pt))
        .with_optional("fo:text-indent", para.spacing.first.map(pt))
        .with_optional("fo:background-color", style.and_then(|style| style.shading).map(rgb));
    match para.spacing.line {
        Some(LineSpacing::Multiple(scale)) if scale.is_finite() => properties.set_attr("fo:line-height", format!("{}%", scale * 100.)),
        Some(LineSpacing::Physical { length: points, exact: true }) => properties.set_attr("fo:line-height", pt(points)),
        Some(LineSpacing::Physical { length: points, exact: false }) => properties.set_attr("style:line-height-at-least", pt(points)),
        _ => (),
    }
    apply_border(&mut properties, para.borders);
    if let Some(tabs) = style.and_then(|style| style.tabs.as_ref()).filter(|tabs| !tabs.is_empty()) {
        let mut tab_stops = El::new("style:tab-stops");
        for tab in tabs {
            let alignment = match tab.appearance.align {
                TabAlign::Center => "center",
                TabAlign::Right => "right",
                TabAlign::Decimal => "char",
                _ => "left",
            };
            tab_stops.push(
                El::new("style:tab-stop")
                    .with_attr("style:position", pt(tab.pos))
                    .with_attr("style:type", alignment)
                    .with_optional("style:leader-text", tab.appearance.leader.char()),
            );
        }
        properties.push(tab_stops);
    }
    if properties.attrs.is_empty() && properties.children.is_empty() { String::new() } else { properties.to_xml() }
}

fn apply_border(element: &mut El, borders: Option<Borders>) {
    let Some(borders) = borders else {
        return;
    };
    for (key, edge) in [
        ("fo:border-top", borders.outer[0]),
        ("fo:border-bottom", borders.outer[2]),
        ("fo:border-left", borders.outer[3]),
        ("fo:border-right", borders.outer[1]),
    ] {
        if let Some(border) = edge {
            let (style, width, color) = (border.style, border.metrics.width, border.color);
            let name = match style {
                BorderStyle::None => "none",
                BorderStyle::Double => "double",
                BorderStyle::Dashed => "dashed",
                BorderStyle::Dotted => "dotted",
                _ => "solid",
            };
            element.set_attr(key, if name == "none" { name.into() } else { format!("{} {} {}", pt(width), name, rgb(color.unwrap_or(Rgb::BLACK))) });
        }
    }
}

fn index_field(block: &FBlock) -> Option<(&'static str, String, bool)> {
    let FBlock::Paragraph(para) = block else {
        return None;
    };
    for item in &para.inlines {
        let (code, wide) = match item {
            Inline::Field { instr, .. } => (instr, false),
            Inline::FieldStart(instr) => (instr, true),
            _ => continue,
        };
        match code.split_ascii_whitespace().next()? {
            "TOC" if !code.contains(" \\c ") => return Some(("text:table-of-content", code.clone(), wide)),
            "INDEX" => return Some(("text:alphabetical-index", code.clone(), wide)),
            "BIBLIOGRAPHY" => return Some(("text:bibliography", code.clone(), wide)),
            _ => {}
        }
    }
    None
}
