use super::{
    attr_pt,
    styles::{self, StyleBook},
};
use crate::Package;
use skaf_docs_flow::{
    self as flow, BoxLook, Cell, Dropped, FBlock, FComment, FTable, Flow, Fmt, Img, Inline, Kind, ListInfo, Meta, Para, RevMark, Spacing, TableExtra,
};
use skaf_docs_reader_model::{
    Document, PartKind, SectionProps,
    para::{Anchor, Float, ShapeKind, Wrap},
    props::VAlign,
    section::{HeaderSet, SectionStart},
};
use skaf_docs_xml::{El, Node};
use std::{collections::HashMap, sync::Arc};

const SPACE_BUDGET: usize = 1 << 20;
const ASSET_BUDGET: usize = 128 << 20;

pub(super) fn read(
    content: &El,
    styles: Option<&El>,
    metadata: Option<&El>,
    package: Option<&Package<'_>>,
    page: &SectionProps,
) -> Result<Document, String> {
    let body = text_body(content)?;
    let mut reader = Reader::new(content, styles, package);
    let meta = metadata_of(metadata.unwrap_or(content));
    let master_name = body
        .elements()
        .find(|p| matches!(p.name.as_str(), "text:p" | "text:h"))
        .and_then(|p| reader.styles.resolve(p.attr("text:style-name")).master);
    let (section, master) = reader.styles.section(master_name.as_deref(), page);
    let (blocks, section, masters) = reader.sections(body, section, master, page);
    let mut document = flow::to_doc_in(&Flow { blocks, meta }, section);
    reader.styles.install(Arc::make_mut(&mut document.styles));
    reader.styles.install_outline(&mut document);
    install_bands(&mut reader, &mut document, masters);
    document.sources = std::mem::take(&mut reader.sources).into_values().collect();
    if let Some(metadata) = metadata.unwrap_or(content).child("office:meta") {
        document.core.modified = value(metadata, "dc:date");
        document.core.last_modified_by = value(metadata, "dc:creator");
        document.core.revision = metadata.child("meta:editing-cycles").and_then(|el| el.text().parse().ok()).unwrap_or(0);
    }
    document.balance_controls();
    if let Some(declarations) = body.child("text:user-field-decls") {
        for field in declarations.children("text:user-field-decl").take(4096) {
            let Some(name) = field.attr("text:name").filter(|name| !name.is_empty() && name.len() <= 256) else {
                continue;
            };
            let data = field.attr("office:string-value").or_else(|| field.attr("office:value")).unwrap_or_default();
            document.custom_props.push(skaf_docs_reader_model::CustomProp {
                name: name.into(),
                value: data.into(),
                kind: "string".into(),
                odf_user_field: true,
                ..Default::default()
            });
        }
    }
    if let Some(metadata) = metadata.unwrap_or(content).child("office:meta") {
        for entry in metadata.children("meta:user-defined").take(4096) {
            if let Some(name) = entry.attr("meta:name").filter(|name| name.len() <= 256 && !name.is_empty()) {
                document.custom_props.push(skaf_docs_reader_model::CustomProp {
                    name: name.into(),
                    kind: entry.attr("meta:value-type").unwrap_or("string").into(),
                    value: entry.text().into_owned(),
                    ..Default::default()
                });
            }
        }
    }
    document.settings.odf = Some(skaf_docs_reader_model::OdfLayout { tabs_from_indent: true });
    Ok(document)
}

fn text_body(root: &El) -> Result<&El, String> {
    if !matches!(root.name.as_str(), "office:document-content" | "office:document") {
        return Err("Invalid OpenDocument Text root".into());
    }
    root.child("office:body").and_then(|body| body.child("office:text")).ok_or_else(|| "Missing OpenDocument text body".into())
}

fn install_bands<'a>(reader: &mut Reader<'a, '_, '_>, doc: &mut Document, masters: Vec<Option<&'a El>>) {
    let mut cache = HashMap::new();
    let bands: Vec<_> = masters
        .into_iter()
        .map(|master| {
            let Some(master) = master else {
                return (HeaderSet::default(), HeaderSet::default());
            };
            *cache.entry(master as *const El).or_insert_with(|| {
                let mut read = |tag: &str, kind| {
                    let node = master.child(tag).filter(|node| node.attr("style:display") != Some("false"))?;
                    let flow = reader.blocks(node, 0);
                    let blocks = flow::part_blocks(doc, &flow);
                    doc.try_add_part(kind, blocks).ok()
                };
                (
                    HeaderSet {
                        default: read("style:header", PartKind::Header),
                        first: read("style:header-first", PartKind::Header),
                        even: read("style:header-left", PartKind::Header),
                    },
                    HeaderSet {
                        default: read("style:footer", PartKind::Footer),
                        first: read("style:footer-first", PartKind::Footer),
                        even: read("style:footer-left", PartKind::Footer),
                    },
                )
            })
        })
        .collect();
    let sections = doc
        .body
        .iter_mut()
        .filter_map(|block| match &**block {
            skaf_docs_reader_model::Block::Text(para) if para.section.is_some() => match Arc::make_mut(block) {
                skaf_docs_reader_model::Block::Text(para) => para.section.as_deref_mut(),
                _ => None,
            },
            _ => None,
        })
        .chain(std::iter::once(&mut doc.last_section));
    for (section, (headers, footers)) in sections.zip(bands) {
        section.headers = headers;
        section.footers = footers;
        section.title_page = headers.first.is_some() || footers.first.is_some();
        doc.settings.even_odd_headers |= headers.even.is_some() || footers.even.is_some();
    }
}

pub(super) fn read_flow(content: &El, styles: Option<&El>, metadata: Option<&El>, package: Option<&Package<'_>>) -> Result<Flow, String> {
    let body = text_body(content)?;
    let mut reader = Reader::new(content, styles, package);
    reader.page_width = reader.styles.section(None, &SectionProps::default()).0.text_width();
    Ok(Flow { blocks: reader.blocks(body, 0), meta: metadata_of(metadata.unwrap_or(content)) })
}

fn value(node: &El, name: &str) -> String {
    node.child(name).map(|el| el.text().into_owned()).unwrap_or_default()
}

fn metadata_of(root: &El) -> Meta {
    let Some(meta) = root.child("office:meta") else {
        return Meta::default();
    };
    let mut author = value(meta, "meta:initial-creator");
    if author.is_empty() {
        author = value(meta, "dc:creator");
    }
    let keywords = meta.children("meta:keyword").map(|el| el.text()).collect::<Vec<_>>().join(", ");
    Meta {
        author,
        keywords,
        title: value(meta, "dc:title"),
        subject: value(meta, "dc:subject"),
        description: value(meta, "dc:description"),
        created: value(meta, "meta:creation-date"),
    }
}

#[derive(Debug, Clone, Copy)]
enum ChangeKind {
    Insert,
    Delete,
    Format,
}
struct Change<'a> {
    mark: RevMark,
    kind: ChangeKind,
    contents: &'a El,
}

struct Reader<'a, 'p, 'bytes> {
    styles: StyleBook<'a>,
    package: Option<&'p Package<'bytes>>,
    images: HashMap<String, Arc<Vec<u8>>>,
    asset_budget: usize,
    page_width: f32,
    spaces: usize,
    cells: usize,
    repeated_bytes: usize,
    list_seq: u32,
    list_ids: HashMap<String, u32>,
    prior_lists: HashMap<String, u32>,
    comment_ids: HashMap<String, u32>,
    comment_seq: u32,
    page_break: bool,
    forms: HashMap<&'a str, (skaf_docs_reader_model::control::ContentControl, String)>,
    changes: HashMap<&'a str, Change<'a>>,
    index_names: HashMap<String, String>,
    sources: std::collections::BTreeMap<String, skaf_docs_reader_model::Source>,
    insertion: Option<RevMark>,
    split: Vec<Vec<Para>>,
    deleted_depth: usize,
}

impl<'a, 'p, 'bytes> Reader<'a, 'p, 'bytes> {
    fn new(content: &'a El, styles: Option<&'a El>, package: Option<&'p Package<'bytes>>) -> Self {
        flow::begin_import();
        let mut changes = HashMap::new();
        if let Some(tracked) =
            content.child("office:body").and_then(|body| body.child("office:text")).and_then(|body| body.child("text:tracked-changes"))
        {
            for (index, record) in tracked.children("text:changed-region").enumerate() {
                let Some(id) = record.attr("text:id").or_else(|| record.attr("xml:id")) else {
                    continue;
                };
                let Some(change) = record.elements().next() else {
                    continue;
                };
                let kind = match change.name.as_str() {
                    "text:insertion" => ChangeKind::Insert,
                    "text:deletion" => ChangeKind::Delete,
                    "text:format-change" => ChangeKind::Format,
                    _ => continue,
                };
                let (author, date) =
                    change.child("office:change-info").map(|info| (value(info, "dc:creator"), value(info, "dc:date"))).unwrap_or_default();
                let mark = RevMark { author, date, id: u32::try_from(index).ok() };
                changes.insert(id, Change { mark, kind, contents: change });
            }
        }
        Self {
            styles: StyleBook::read(styles.into_iter().chain([content])),
            package,
            images: HashMap::new(),
            asset_budget: ASSET_BUDGET,
            page_width: SectionProps::default().text_width(),
            spaces: SPACE_BUDGET,
            cells: 0,
            repeated_bytes: 32 << 20,
            list_seq: 0,
            list_ids: HashMap::new(),
            prior_lists: HashMap::new(),
            comment_ids: HashMap::new(),
            comment_seq: 0,
            page_break: false,
            changes,
            sources: Default::default(),
            index_names: HashMap::new(),
            forms: super::forms::read(content),
            insertion: None,
            split: Vec::new(),
            deleted_depth: 0,
        }
    }

    fn sections(
        &mut self,
        body: &El,
        mut active: SectionProps,
        mut master: Option<&'a El>,
        fallback: &SectionProps,
    ) -> (Vec<FBlock>, SectionProps, Vec<Option<&'a El>>) {
        let mut blocks = Vec::new();
        self.page_width = active.text_width();
        let mut masters = Vec::new();
        let mut restore = None;
        for child in body.elements() {
            if matches!(child.name.as_str(), "text:p" | "text:h") {
                let look = self.styles.resolve(child.attr("text:style-name"));
                if let Some(name) = look.master.as_deref() {
                    if Some(name) != master.and_then(|el| el.attr("style:name")) || look.page_restart.is_some() {
                        let (mut next, next_master) = self.styles.section(Some(name), fallback);
                        next.page_num_start = look.page_restart;
                        next.start = SectionStart::NextPage;
                        if !blocks.is_empty() {
                            section_end(&mut blocks, active, &mut masters, master);
                        }
                        active = next;
                        self.page_width = active.text_width();
                        master = next_master;
                    }
                    restore = None;
                } else if let Some(previous) = restore.take() {
                    section_end(&mut blocks, active, &mut masters, master);
                    active = previous;
                }
                blocks.extend(self.paragraph(child).into_iter().map(FBlock::paragraph));
            } else if child.is("text:section") {
                let columns = child.attr("text:style-name").and_then(|name| self.styles.columns.get(name)).cloned();
                if let Some(columns) = columns {
                    let previous = restore.take().unwrap_or_else(|| active.clone());
                    let mut next = previous.clone();
                    next.start = SectionStart::Continuous;
                    next.page_num_start = None;
                    next.columns = columns;
                    section_end(&mut blocks, active, &mut masters, master);
                    active = next;
                    let mut previous = previous;
                    previous.start = SectionStart::Continuous;
                    previous.page_num_start = None;
                    restore = Some(previous);
                }
                blocks.extend(self.blocks(child, 1));
            } else {
                if let Some(previous) = restore.take()
                    && matches!(child.name.as_str(), "text:list" | "table:table")
                {
                    section_end(&mut blocks, active, &mut masters, master);
                    active = previous;
                }
                match child.name.as_str() {
                    "draw:frame" | "draw:g" => {
                        if let Some(object) = self.drawing(child, 0) {
                            blocks.push(FBlock::paragraph(Para { inlines: vec![object], ..Para::default() }));
                        }
                    }
                    "text:list" => self.list(child, "", 0, None, &mut blocks),
                    "table:table" => {
                        if let Some(table) = self.table(child, 1) {
                            blocks.push(FBlock::table(table));
                        }
                    }
                    "text:table-of-content" | "text:illustration-index" | "text:table-index" | "text:alphabetical-index" | "text:bibliography" => {
                        blocks.extend(self.index(child, 1));
                    }
                    _ => {}
                }
            }
        }
        masters.push(master);
        (blocks, active, masters)
    }

    fn blocks(&mut self, el: &El, depth: usize) -> Vec<FBlock> {
        if depth > 32 {
            return Vec::new();
        }
        let mut blocks = Vec::new();
        for child in el.elements() {
            match child.name.as_str() {
                "text:p" | "text:h" => blocks.extend(self.paragraph(child).into_iter().map(FBlock::paragraph)),
                "text:list" => self.list(child, "", 0, None, &mut blocks),
                "table:table" => {
                    if let Some(table) = self.table(child, depth + 1) {
                        blocks.push(FBlock::table(table));
                    }
                }
                "text:section"
                | "text:index-body"
                | "text:table-of-content"
                | "text:illustration-index"
                | "text:table-index"
                | "text:alphabetical-index" => {
                    blocks.extend(self.blocks(child, depth + 1));
                }
                "draw:frame" | "draw:g" => {
                    if let Some(object) = self.drawing(child, 0) {
                        blocks.push(FBlock::paragraph(Para { inlines: vec![object], ..Para::default() }));
                    }
                }
                _ => {}
            }
        }
        blocks
    }

    fn index(&mut self, element: &El, depth: usize) -> Vec<FBlock> {
        let code = match element.local() {
            "table-of-content" => {
                let levels =
                    element.child("text:table-of-content-source").and_then(|source| source.attr_u32("text:outline-level")).unwrap_or(3).clamp(1, 9);
                format!("TOC \\o \"1-{levels}\" \\h \\u")
            }
            "alphabetical-index" => "INDEX".into(),
            "bibliography" => "BIBLIOGRAPHY".into(),
            "illustration-index" => "TOC \\c Figure".into(),
            "table-index" => "TOC \\c Table".into(),
            _ => return Vec::new(),
        };
        let body = element.child("text:index-body").unwrap_or(element);
        let mut blocks = Vec::new();
        for child in body.elements() {
            if child.is("text:index-title") {
                let mut title = self.blocks(child, depth + 1);
                if let Some(FBlock::Paragraph(first)) = title.first_mut()
                    && code.starts_with("TOC")
                {
                    first.extra.get_or_insert_with(Default::default).style = Some("TOCHeading".into());
                }
                blocks.append(&mut title);
            } else if matches!(child.name.as_str(), "text:p" | "text:h") {
                let mut contents = self.paragraph(child);
                if code.starts_with("TOC") {
                    let entry = styles::toc_name(child.attr("text:style-name").unwrap_or_default()).unwrap_or_else(|| "TOC1".into());
                    for para in &mut contents {
                        para.extra.get_or_insert_with(Default::default).style = Some(entry.clone());
                    }
                }
                blocks.extend(contents.into_iter().map(FBlock::paragraph));
            }
        }
        if blocks.is_empty() {
            blocks.push(FBlock::paragraph(Para::default()));
        }
        if let Some(FBlock::Paragraph(first)) = blocks.first_mut() {
            first.inlines.insert(0, Inline::FieldStart(code));
        }
        if let Some(FBlock::Paragraph(last)) = blocks.last_mut() {
            last.inlines.push(Inline::FieldEnd);
        }
        blocks
    }

    fn paragraph(&mut self, el: &El) -> Vec<Para> {
        self.split.push(Vec::new());
        let name = el.attr("text:style-name");
        let style = self.styles.resolve(name);
        let props = &style.paragraph;
        let kind = if el.is("text:h") {
            Kind::Heading(el.attr_u32("text:outline-level").unwrap_or(1).clamp(1, 6) as u8)
        } else {
            style.kind.unwrap_or_default()
        };
        let mut para = Para {
            kind,
            align: props.align,
            rtl: props.bidi == Some(true),
            keep_next: props.keep_next == Some(true),
            page_break: std::mem::take(&mut self.page_break) || props.page_break_before == Some(true),
            spacing: Spacing {
                before: props.space_before,
                after: props.space_after,
                line: props.line_spacing,
                left: props.indent_left,
                right: props.indent_right,
                first: props.indent_first,
                ..Spacing::default()
            },
            borders: props.borders.filter(|_| kind != Kind::Rule),
            ..Para::default()
        };
        let mut extra = props.clone();
        if kind == Kind::Normal {
            extra.style = name.filter(|name| self.styles.records.get(*name).is_some_and(|style| !style.automatic)).map(str::to_owned);
        }
        extra.outline_level = el.attr_u32("text:outline-level").and_then(|n| n.checked_sub(1)).map(|n| n.min(8) as u8);
        if !extra.is_empty() {
            para.extra = Some(Box::new(extra));
        }
        let mut chars = style.character;
        if let (Some(tabs), Some(indent)) = (para.extra.as_deref_mut().and_then(|p| p.tabs.as_mut()), props.indent_left) {
            for tab in tabs {
                tab.pos += indent;
            }
        }
        if kind == Kind::Code && chars.font.as_deref() == Some(flow::MONO_FONT) {
            chars.font = None;
        }
        let format = styles::as_format(&chars);
        let mut whitespace = Whitespace::default();
        self.inline(el, &format, &mut para, &mut whitespace, 0);
        if para.textless() && !chars.is_empty() {
            para.mark = Some(Box::new(chars));
        }
        self.page_break = style.break_after;
        let mut paras = self.split.pop().unwrap_or_default();
        paras.push(para);
        paras
    }

    fn inline(&mut self, el: &El, inherited: &Fmt, para: &mut Para, ws: &mut Whitespace, depth: usize) {
        if depth > 64 {
            return;
        }
        for node in &el.children {
            match node {
                Node::Text(text) => {
                    let mut fmt = inherited.clone();
                    fmt.ins = self.insertion.clone().or(fmt.ins);
                    ws.characters(para, &fmt, text);
                }
                Node::El(element) => self.inline_element(element, inherited, para, ws, depth),
                _ => {}
            }
        }
    }

    fn inline_element(&mut self, element: &El, inherited: &Fmt, para: &mut Para, ws: &mut Whitespace, depth: usize) {
        let role = element.name.as_str();
        match role {
            "text:span" => {
                let mut props = inherited.extra.as_deref().cloned().unwrap_or_else(|| flow::char_props(inherited));
                let style = self.styles.resolve(element.attr("text:style-name"));
                props.overlay(&style.character);
                let mut format = styles::as_format(&props);
                format.link.clone_from(&inherited.link);
                format.ins.clone_from(&inherited.ins);
                format.del.clone_from(&inherited.del);
                self.inline(element, &format, para, ws, depth + 1);
            }
            "text:a" => {
                let mut format = inherited.clone();
                format.link = element.attr("xlink:href").filter(|link| skaf_docs_reader_model::link::is_safe_href(link)).and_then(flow::kept_link);
                self.inline(element, &format, para, ws, depth + 1);
            }
            "text:s" => {
                ws.flush(para, inherited);
                let requested = element.attr_u32("text:c").unwrap_or(1).max(1) as usize;
                let count = requested.min(self.spaces).max(1);
                self.spaces = self.spaces.saturating_sub(count);
                if count < requested {
                    flow::dropped(Dropped::Spaces);
                }
                let mut format = inherited.clone();
                format.ins = self.insertion.clone().or(format.ins);
                para.push_text(&" ".repeat(count), &format);
                ws.visible = true;
            }
            "text:tab" | "text:line-break" => {
                ws.pending = None;
                para.push_text(if role == "text:tab" { "\t" } else { "\n" }, inherited);
                ws.visible = true;
            }
            "text:soft-page-break" => {}
            "text:bookmark"
            | "text:bookmark-start"
            | "text:bookmark-end"
            | "text:reference-mark-start"
            | "text:reference-mark-end"
            | "text:reference-mark" => {
                if let Some(name) = element.attr("text:name").filter(|name| !name.is_empty()) {
                    ws.flush(para, inherited);
                    para.inlines.push(if role.ends_with("-end") { Inline::AnchorEnd(name.into()) } else { Inline::Anchor(name.into()) });
                }
            }
            "text:ruby" => {
                let base = value(element, "text:ruby-base");
                let ruby = value(element, "text:ruby-text");
                ws.add(para, inherited, Inline::Ruby { base, ruby, fmt: inherited.clone() });
            }
            "text:note" => {
                let endnote = element.attr("text:note-class") == Some("endnote");
                let citation = element.child("text:note-citation");
                let custom = citation
                    .map(|el| {
                        el.attr("text:label").map(str::to_owned).unwrap_or_else(|| {
                            let value = el.text();
                            if value.chars().all(|ch| ch.is_ascii_digit()) { String::new() } else { value.into_owned() }
                        })
                    })
                    .unwrap_or_default();
                let content = element.child("text:note-body").map(|body| self.blocks(body, depth + 1)).unwrap_or_default();
                ws.add(para, inherited, Inline::Note { endnote, custom, blocks: content, fmt: inherited.clone() });
            }
            "office:annotation" => {
                self.comment_seq += 1;
                let id = self.comment_seq;
                if let Some(name) = element.attr("office:name") {
                    self.comment_ids.insert(name.into(), id);
                }
                let info = FComment {
                    author: value(element, "dc:creator"),
                    date: value(element, "dc:date"),
                    initials: value(element, "meta:creator-initials"),
                    resolved: element.attr("loext:resolved") == Some("true"),
                    parent: None,
                    blocks: self.blocks(element, depth + 1),
                };
                ws.add(para, inherited, Inline::Comment { id, comment: Box::new(info) });
            }
            "office:annotation-end" => {
                if let Some(&id) = element.attr("office:name").and_then(|name| self.comment_ids.get(name)) {
                    ws.add(para, inherited, Inline::CommentEnd(id));
                }
            }
            "math:math" => {
                if let Some(math) = skaf_docs_equations::mathml::parse(&element.to_xml())
                    && let Some((linear, display)) = skaf_docs_equations::mathml::read(&math)
                {
                    ws.add(para, inherited, Inline::Equation { linear, display });
                }
            }
            "draw:control" => {
                if let Some((control, text)) = element.attr("draw:control").and_then(|id| self.forms.get(id)) {
                    let mut control = control.clone();
                    if let (Some(w), Some(h)) = (attr_pt(element, "svg:width"), attr_pt(element, "svg:height")) {
                        control.form_size = Some([w, h]);
                    }
                    ws.add(para, inherited, Inline::Control { control: Box::new(control), text: text.clone(), fmt: inherited.clone() });
                }
            }
            "draw:frame" | "draw:g" | "draw:rect" | "draw:ellipse" | "draw:line" | "draw:custom-shape" => {
                if let Some(drawing) = self.drawing(element, 0) {
                    ws.add(para, inherited, drawing);
                }
            }
            "text:change-start" => {
                if let Some(change) = element.attr("text:change-id").and_then(|id| self.changes.get(id))
                    && matches!(change.kind, ChangeKind::Insert)
                {
                    self.insertion = Some(change.mark.clone());
                }
            }
            "text:change-end" => self.insertion = None,
            "text:change" if self.deleted_depth < 8 => {
                if let Some(change) = element.attr("text:change-id").and_then(|id| self.changes.get(id))
                    && matches!(change.kind, ChangeKind::Delete)
                {
                    let mut format = inherited.clone();
                    let mark = change.mark.clone();
                    let contents = change.contents;
                    format.del = Some(mark.clone());
                    ws.flush(para, inherited);
                    let saved = self.insertion.take();
                    self.deleted_depth += 1;
                    let mut removed = contents.elements().filter(|node| matches!(node.name.as_str(), "text:p" | "text:h")).peekable();
                    while let Some(source) = removed.next() {
                        self.inline(source, &format, para, ws, depth + 1);
                        if removed.peek().is_some() {
                            let mut next = Para::new(para.kind);
                            next.align = para.align;
                            next.rtl = para.rtl;
                            next.spacing = para.spacing;
                            para.mark_del = Some(Box::new(mark.clone()));
                            let complete = std::mem::replace(para, next);
                            if let Some(output) = self.split.last_mut() {
                                output.push(complete);
                            }
                            *ws = Whitespace::default();
                        }
                    }
                    self.deleted_depth -= 1;
                    self.insertion = saved;
                }
            }
            "text:alphabetical-index-mark" | "text:alphabetical-index-mark-start" => {
                if let Some(entry) = element.attr("text:string-value").filter(|entry| !entry.is_empty()) {
                    hidden_field(para, format!("XE {}", quote_field(entry)));
                } else if let Some(id) = field_name(element.attr("text:id")) {
                    ws.flush(para, inherited);
                    self.index_names.insert(id.to_owned(), para.text());
                }
            }
            "text:alphabetical-index-mark-end" => {
                if let Some(prior) = field_name(element.attr("text:id")).and_then(|id| self.index_names.remove(id)) {
                    let text = para.text();
                    let range = text.get(prior.len()..).unwrap_or_default().trim();
                    if !range.is_empty() {
                        hidden_field(para, format!("XE {}", quote_field(range)));
                    }
                }
            }
            "text:bibliography-mark" => {
                if let Some(tag) = field_name(element.attr("text:identifier")) {
                    if self.sources.len() < 4096 {
                        let attr = |name| element.attr(name).unwrap_or_default().chars().take(4096).collect::<String>();
                        let kind = match element.attr("text:bibliography-type") {
                            Some("book") => "Book",
                            Some("article") => "JournalArticle",
                            _ => "Misc",
                        };
                        self.sources.entry(tag.into()).or_insert_with(|| skaf_docs_reader_model::Source {
                            tag: tag.into(),
                            kind: kind.into(),
                            author: attr("text:author"),
                            title: attr("text:title"),
                            year: attr("text:year"),
                            publisher: attr("text:publisher"),
                            journal: attr("text:journal"),
                            url: attr("text:url"),
                            ..Default::default()
                        });
                    }
                    ws.add(
                        para,
                        inherited,
                        Inline::Field { instr: format!("CITATION {tag}"), result: element.deep_text(), fmt: inherited.clone(), locked: false },
                    );
                }
            }
            "text:variable-set" => {
                if let Some(name) = field_name(element.attr("text:name")) {
                    let value = element
                        .attr("office:string-value")
                        .or_else(|| element.attr("office:value"))
                        .map(str::to_owned)
                        .unwrap_or_else(|| element.text().into_owned());
                    let instr = format!("SET {name} {}", quote_field(&value));
                    ws.add(para, inherited, Inline::Field { instr, result: String::new(), fmt: inherited.clone(), locked: false });
                    if element.attr("text:display") != Some("none") {
                        ws.add(
                            para,
                            inherited,
                            Inline::Field {
                                instr: format!("REF {name}"),
                                result: element.text().into_owned(),
                                fmt: inherited.clone(),
                                locked: false,
                            },
                        );
                    }
                }
            }
            "text:page-number"
            | "text:page-count"
            | "text:date"
            | "text:time"
            | "text:title"
            | "text:subject"
            | "text:author-name"
            | "text:creation-date"
            | "text:bookmark-ref"
            | "text:reference-ref"
            | "text:sequence"
            | "text:sequence-ref"
            | "text:chapter"
            | "text:user-field-get"
            | "text:user-defined"
            | "text:variable-get" => {
                let instr = match role {
                    "text:page-number" => "PAGE".into(),
                    "text:page-count" => "NUMPAGES".into(),
                    "text:date" => "DATE".into(),
                    "text:time" => "TIME".into(),
                    "text:title" => "TITLE".into(),
                    "text:subject" => "SUBJECT".into(),
                    "text:author-name" => "AUTHOR".into(),
                    "text:creation-date" => "CREATEDATE".into(),
                    "text:sequence" => {
                        let Some(name) = field_name(element.attr("text:name")) else {
                            return;
                        };
                        format!("SEQ {name}")
                    }
                    "text:chapter" => {
                        let level = element.attr_u32("text:outline-level").unwrap_or(1).clamp(1, 9);
                        format!("STYLEREF \"Heading {level}\"")
                    }
                    "text:user-field-get" | "text:user-defined" => {
                        let Some(name) = element.attr("text:name").filter(|name| name.len() <= 256) else {
                            return;
                        };
                        format!("DOCPROPERTY {}", quote_field(name))
                    }
                    "text:variable-get" => {
                        let Some(name) = field_name(element.attr("text:name")) else {
                            return;
                        };
                        format!("REF {name}")
                    }
                    _ => {
                        let Some(target) = field_name(element.attr("text:ref-name")) else {
                            return;
                        };
                        if element.attr("text:reference-format") == Some("page") {
                            format!("PAGEREF {target} \\h")
                        } else {
                            format!("REF {target} \\h")
                        }
                    }
                };
                let result = element.text().into_owned();
                let anchor = (role == "text:sequence").then(|| field_name(element.attr("text:ref-name"))).flatten();
                if let Some(anchor) = anchor {
                    ws.flush(para, inherited);
                    let category = element.attr("text:name").unwrap_or_default();
                    let previous = para.inlines.last().and_then(|inline| {
                        if let Inline::Text(text, fmt) = inline {
                            let trim = text.trim_end();
                            let at = trim.len().checked_sub(category.len())?;
                            (trim.get(at..) == Some(category)).then(|| (at, text[at..].to_owned(), fmt.clone()))
                        } else {
                            None
                        }
                    });
                    if let Some((position, text, format)) = previous {
                        if let Some(Inline::Text(current, _)) = para.inlines.last_mut() {
                            current.truncate(position);
                        }
                        para.inlines.push(Inline::Anchor(anchor.to_owned()));
                        para.push_text(&text, &format);
                    } else {
                        para.inlines.push(Inline::Anchor(anchor.to_owned()));
                    }
                }
                ws.add(para, inherited, Inline::Field { instr, result, fmt: inherited.clone(), locked: element.attr("text:fixed") == Some("true") });
                if let Some(anchor) = anchor {
                    para.inlines.push(Inline::AnchorEnd(anchor.to_owned()));
                }
            }
            "office:binary-data" | "svg:title" | "svg:desc" => {}
            _ => self.inline(element, inherited, para, ws, depth + 1),
        }
    }

    fn list(&mut self, list: &El, inherited: &str, depth: u8, parent: Option<u32>, output: &mut Vec<FBlock>) {
        if depth >= 9 {
            return;
        }
        let style = list.attr("text:style-name").unwrap_or(inherited);
        let explicit = list.attr("text:continue-list").and_then(|name| self.list_ids.get(name)).copied();
        let continuing = (list.attr("text:continue-numbering") == Some("true")).then(|| self.prior_lists.get(style).copied()).flatten();
        let id = explicit.or(continuing).or(parent).unwrap_or_else(|| {
            self.list_seq = self.list_seq.saturating_add(1);
            self.list_seq
        });
        if let Some(xml_id) = list.attr("xml:id") {
            self.list_ids.insert(xml_id.into(), id);
        }
        self.prior_lists.insert(style.into(), id);
        let level = self.styles.list_style(style, depth);
        for entry in list.elements() {
            if !matches!(entry.name.as_str(), "text:list-item" | "text:list-header") {
                continue;
            }
            let mut numbered = entry.is("text:list-item");
            for child in entry.elements() {
                match child.name.as_str() {
                    "text:p" | "text:h" => {
                        for mut para in self.paragraph(child) {
                            if numbered {
                                para.list = Some(ListInfo {
                                    ordered: level.ordered,
                                    level: depth,
                                    list: id,
                                    num: 0,
                                    start: entry.attr_u32("text:start-value").unwrap_or(level.start),
                                    label: level.label,
                                });
                            } else {
                                para.item = Some(depth);
                                if entry.is("text:list-item") && para.spacing.left.is_none() {
                                    // Model numbering supplies this margin to the item's first line.
                                    para.spacing.left = Some(36. + f32::from(depth) * 18.);
                                }
                            }
                            output.push(FBlock::paragraph(para));
                            numbered = false;
                        }
                    }
                    "text:list" => self.list(child, style, depth + 1, Some(id), output),
                    _ => {}
                }
            }
        }
    }

    fn table(&mut self, element: &El, depth: usize) -> Option<FTable> {
        let mut table = FTable::default();
        if depth > flow::MAX_DEPTH {
            return None;
        }
        let mut heights = Vec::new();
        let mut extra = TableExtra::default();
        if let Some(props) = self.styles.layout(element, "table:style-name") {
            extra.width = attr_pt(props, "style:width");
            extra.width_pct = props.attr("style:rel-width").and_then(super::percentage);
            extra.rtl = props.attr("style:writing-mode").is_some_and(|mode| mode.starts_with("rl"));
            extra.align = match props.attr("table:align") {
                Some("center") => Some(skaf_docs_reader_model::Align::Center),
                Some("right") => Some(skaf_docs_reader_model::Align::Right),
                Some("left") => Some(skaf_docs_reader_model::Align::Left),
                _ => None,
            };
            extra.space = [attr_pt(props, "fo:margin-top"), attr_pt(props, "fo:margin-bottom")];
        }
        for column in element.children("table:table-column") {
            let repeat = column.attr_u32("table:number-columns-repeated").unwrap_or(1).max(1) as usize;
            let count = repeat.min(skaf_docs_reader_model::table::MAX_COLS.saturating_sub(table.widths.len()));
            let width = self.styles.layout(column, "table:style-name").and_then(|p| attr_pt(p, "style:column-width")).unwrap_or_default();
            table.widths.extend(std::iter::repeat_n(width, count));
        }
        let mut queue = Vec::new();
        for child in element.elements() {
            match child.name.as_str() {
                "table:table-row" => queue.push((child, false)),
                "table:table-header-rows" | "table:table-rows" | "table:table-row-group" => {
                    queue.extend(child.children("table:table-row").map(|row| (row, child.is("table:table-header-rows"))));
                }
                _ => {}
            }
        }
        for (row, header) in queue.into_iter().take(skaf_docs_reader_model::table::MAX_ROWS) {
            if self.cells >= flow::MAX_TABLE_CELLS {
                break;
            }
            let mut cells = Vec::new();
            let mut horizontal_covers = 0;
            let mut row_size = 0usize;
            for el in row.elements().filter(|el| matches!(el.name.as_str(), "table:table-cell" | "table:covered-table-cell")) {
                if cells.len() >= skaf_docs_reader_model::table::MAX_COLS || self.cells >= flow::MAX_TABLE_CELLS {
                    break;
                }
                let colspan = el.attr_u32("table:number-columns-spanned").unwrap_or(1).clamp(1, 63);
                let rowspan = el.attr_u32("table:number-rows-spanned").unwrap_or(1).clamp(1, 1000);
                let covered = el.is("table:covered-table-cell");
                let requested = (el.attr_u32("table:number-columns-repeated").unwrap_or(1).max(1)) as usize;
                let requested = if covered {
                    let skip = requested.min(horizontal_covers);
                    horizontal_covers -= skip;
                    requested - skip
                } else {
                    horizontal_covers = colspan.saturating_sub(1) as usize;
                    requested
                };
                if requested == 0 {
                    continue;
                }
                let mut blocks = self.blocks(el, depth);
                if blocks.is_empty() && !covered {
                    let text = el.attr("office:string-value").or_else(|| el.attr("office:value"));
                    if let Some(text) = text {
                        let mut p = Para::default();
                        p.push_text(text, &Fmt::default());
                        blocks.push(FBlock::paragraph(p));
                    }
                }
                if let Some(formula) = el.attr("table:formula").and_then(table_formula) {
                    let cached = el.attr("office:value").map(str::to_owned).unwrap_or_else(|| {
                        blocks
                            .iter()
                            .filter_map(|b| match b {
                                FBlock::Paragraph(p) => Some(p.text()),
                                _ => None,
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    });
                    blocks = vec![FBlock::paragraph(Para {
                        inlines: vec![Inline::Field { instr: formula, result: cached, fmt: Fmt::default(), locked: false }],
                        ..Para::default()
                    })];
                }
                let props =
                    self.styles.layout(el, "table:style-name").or_else(|| self.styles.layout(row, "table:default-cell-style-name")).unwrap_or(el);
                let base_padding = attr_pt(props, "fo:padding");
                let padding: [Option<f32>; 4] =
                    ["fo:padding-top", "fo:padding-left", "fo:padding-bottom", "fo:padding-right"].map(|key| attr_pt(props, key).or(base_padding));
                let padding = padding.iter().any(Option::is_some).then(|| padding.map(|v| v.unwrap_or_default()));
                let weight = repeat_cost(&blocks);
                let basis = Cell {
                    blocks,
                    colspan,
                    rowspan,
                    covered,
                    header,
                    vmerge_restart: rowspan > 1,
                    valign: match props.attr("style:vertical-align") {
                        Some("middle") => Some(VAlign::Center),
                        Some("bottom") => Some(VAlign::Bottom),
                        Some("top") => Some(VAlign::Top),
                        _ => None,
                    },
                    shading: props.attr("fo:background-color").and_then(flow::parse_color),
                    borders: styles::borders(props),
                    margins: padding,
                    ..Cell::default()
                };
                let remaining = (skaf_docs_reader_model::table::MAX_COLS - cells.len()).min(flow::MAX_TABLE_CELLS - self.cells);
                let repeat = requested.min(remaining).min(1 + self.repeated_bytes / weight);
                if repeat < requested {
                    flow::dropped(Dropped::TableCells);
                }
                self.repeated_bytes = self.repeated_bytes.saturating_sub(weight.saturating_mul(repeat.saturating_sub(1)));
                cells.extend(std::iter::repeat_n(basis, repeat));
                self.cells += repeat;
                row_size = row_size.saturating_add(weight.saturating_mul(repeat));
            }
            if cells.is_empty() {
                continue;
            }
            let repeat = row.attr_u32("table:number-rows-repeated").unwrap_or(1).max(1) as usize;
            let copies = repeat
                .min(skaf_docs_reader_model::table::MAX_ROWS.saturating_sub(table.rows.len()))
                .min((flow::MAX_TABLE_CELLS.saturating_sub(self.cells)) / cells.len() + 1)
                .min(1 + self.repeated_bytes / row_size.max(1));
            if copies == 0 {
                break;
            }
            if copies < repeat {
                flow::dropped(Dropped::TableCells);
            }
            self.repeated_bytes = self.repeated_bytes.saturating_sub(row_size.saturating_mul(copies - 1));
            self.cells += (copies - 1) * cells.len();
            table.rows.extend(std::iter::repeat_n(cells, copies));
            let height = self.styles.layout(row, "table:style-name").and_then(|props| {
                attr_pt(props, "style:row-height").map(|h| (h, true)).or_else(|| attr_pt(props, "style:min-row-height").map(|h| (h, false)))
            });
            heights.extend(std::iter::repeat_n(height, copies));
        }
        table.borderless = true;
        extra.header_rows = table.rows.iter().take_while(|row| row.iter().all(|cell| cell.header)).count();
        extra.heights = heights;
        table.extra = Some(Box::new(extra));
        (!table.rows.is_empty()).then_some(table)
    }

    fn asset(&mut self, path: &str) -> Option<Arc<Vec<u8>>> {
        let path = path.strip_prefix("./").unwrap_or(path);
        if path.is_empty() || path.contains(['\\', ':', '\0']) || path.split('/').any(|part| part.is_empty() || matches!(part, "." | "..")) {
            return None;
        }
        if let Some(found) = self.images.get(path) {
            return Some(Arc::clone(found));
        }
        let data = self.package?.read(path).ok()?;
        self.asset_budget = self.asset_budget.checked_sub(data.len())?;
        let data = Arc::new(data);
        self.images.insert(path.to_owned(), Arc::clone(&data));
        Some(data)
    }

    fn embedded(&mut self, frame: &El, replacement: Option<Arc<Vec<u8>>>) -> Option<Arc<flow::OdfObject>> {
        let object = frame.child("draw:object").or_else(|| frame.child("draw:object-ole"))?;
        let path = object.attr("xlink:href")?.trim_start_matches("./").trim_end_matches('/');
        let package = self.package?;
        let ole = object.is("draw:object-ole");
        let mut files = Vec::new();
        if ole {
            let name = path.rsplit('/').next().filter(|s| !s.is_empty())?;
            files.push((name.into(), self.asset(path)?));
        } else {
            let kind = format!("{path}/");
            for name in package.names().filter(|name| name.starts_with(&kind) && !name.ends_with('/')).take(flow::odf_object::MAX_FILES) {
                if let Some(data) = self.asset(name) {
                    files.push((name[kind.len()..].to_owned(), data));
                }
            }
        }
        if files.is_empty() {
            return None;
        }
        let mime = files
            .iter()
            .find(|(name, _)| name == "mimetype")
            .and_then(|(_, data)| std::str::from_utf8(data).ok())
            .filter(|mime| mime.len() < 256)
            .unwrap_or(if ole { "application/vnd.sun.star.oleobject" } else { "application/vnd.oasis.opendocument.spreadsheet" })
            .to_owned();
        Some(Arc::new(flow::OdfObject { files, mime, replacement, ole }))
    }

    fn drawing(&mut self, element: &El, depth: usize) -> Option<Inline> {
        if depth > flow::MAX_GROUP_DEPTH {
            return None;
        }
        let w = attr_pt(element, "svg:width").filter(|n| *n > 0.);
        let h = attr_pt(element, "svg:height").filter(|n| *n > 0.);
        let placement = image_float(element);
        if element.is("draw:g") {
            let members: Vec<_> = element
                .elements()
                .take(1000)
                .filter_map(|child| {
                    Some(flow::Member {
                        x: attr_pt(child, "svg:x").unwrap_or_default(),
                        y: attr_pt(child, "svg:y").unwrap_or_default(),
                        inline: self.drawing(child, depth + 1)?,
                        link: None,
                    })
                })
                .collect();
            let bound = |width: bool| {
                members
                    .iter()
                    .map(|member| {
                        let (x, y) = dimensions(&member.inline);
                        if width { member.x + x } else { member.y + y }
                    })
                    .fold(1., f32::max)
            };
            let (w, h) = (w.unwrap_or_else(|| bound(true)), h.unwrap_or_else(|| bound(false)));
            return (!members.is_empty()).then_some(Inline::Group { w, h, float: placement, members, link: None });
        }
        if let Some(object) = element.child("draw:object") {
            let graph = object.child("office:document").and_then(super::charts::read).or_else(|| {
                let path = object.attr("xlink:href")?.trim_end_matches('/');
                let data = self.asset(&format!("{path}/content.xml"))?;
                super::charts::read(&super::xml(&data).ok()?)
            });
            if let Some(spec) = graph {
                return Some(Inline::Chart(flow::Chart {
                    spec: Arc::new(spec),
                    w: w.unwrap_or(360.),
                    h: h.unwrap_or(216.),
                    alt: value(element, "svg:desc"),
                    float: placement,
                    source: None,
                }));
            }
        }
        if let Some(image) = element.child("draw:image") {
            let data = if let Some(href) = image.attr("xlink:href") {
                self.asset(href)?
            } else {
                let inline = image.child("office:binary-data")?.text();
                let data = flow::base64_decode(&inline)?;
                self.asset_budget = self.asset_budget.checked_sub(data.len())?;
                Arc::new(data)
            };
            let alt = value(element, "svg:desc");
            let alt = if alt.is_empty() { value(element, "svg:title") } else { alt };
            let object = self.embedded(element, Some(Arc::clone(&data)));
            let guessed = flow::sniff_image(&data).map(|ext| (ext, flow::image_px(&data).map(|(w, h)| (w as f32 * 0.75, h as f32 * 0.75))));
            let (data, ext, natural) = if let Some((ext, natural)) = guessed {
                (data, ext, natural)
            } else if let Some(kind) = skaf_docs_metafile::sniff(&data) {
                let ext = match kind {
                    skaf_docs_metafile::Kind::Emf => "emf",
                    skaf_docs_metafile::Kind::Wmf => "wmf",
                };
                let natural = skaf_docs_metafile::size(&data).ok();
                (data, ext, natural)
            } else if let Some(ext) = image.attr("xlink:href").and_then(|path| path.rsplit_once('.')).map(|(_, ext)| ext).filter(|ext| *ext == "svg")
            {
                (data, ext, None)
            } else if object.is_some() {
                (fallback_preview()?, "png", None)
            } else {
                return None;
            };
            let (nw, nh) = natural.filter(|(w, h)| *w > 0. && *h > 0.).unwrap_or((72., 72.));
            let (width, height) = match (w, h) {
                (Some(w), Some(h)) => (w, h),
                (Some(w), None) => (w, w / nw * nh),
                (None, Some(h)) => (h / nh * nw, h),
                (None, None) => {
                    let scale = (self.page_width.max(1.) / nw).min(1.);
                    (nw * scale, nh * scale)
                }
            };
            let image = Img { data, ext: ext.into(), w: width, h: height, alt, float: placement, object, crop: [0.; 4], link: None };
            return Some(Inline::Image(image));
        }
        if let Some(object) = element.child("draw:object") {
            if let Some(math) = object.child("math:math") {
                let parsed = skaf_docs_equations::mathml::parse(&math.to_xml())?;
                let (linear, display) = skaf_docs_equations::mathml::read(&parsed)?;
                return Some(Inline::Equation { linear, display });
            }
            if let Some(path) = object.attr("xlink:href") {
                let name = format!("{}/content.xml", path.trim_end_matches('/'));
                if let Some(data) = self.asset(&name)
                    && let Ok(root) = super::xml(&data)
                    && let Some(body) = root.child("office:body")
                    && let Some(math) = body.child("math:math")
                {
                    let parsed = skaf_docs_equations::mathml::parse(&math.to_xml())?;
                    let (linear, display) = skaf_docs_equations::mathml::read(&parsed)?;
                    return Some(Inline::Equation { linear, display });
                }
            }
        }
        let bbox = element.child("draw:text-box");
        let kind = match element.name.as_str() {
            "draw:ellipse" => ShapeKind::Ellipse,
            "draw:line" => ShapeKind::Line,
            _ if bbox.is_some() => ShapeKind::TextBox,
            "draw:rect" | "draw:custom-shape" => ShapeKind::Rectangle,
            _ => return None,
        };
        let blocks = bbox.map(|body| self.blocks(body, depth + 1)).unwrap_or_default();
        let look = BoxLook {
            fill: element.attr("draw:fill-color").and_then(flow::parse_color).map(skaf_docs_reader_model::fill::Fill::solid),
            line: element
                .attr("svg:stroke-color")
                .and_then(flow::parse_color)
                .map(|color| (color, attr_pt(element, "svg:stroke-width").unwrap_or(0.75))),
            ..BoxLook::default()
        };
        Some(Inline::Shape { kind, w: w.unwrap_or(72.), h: h.unwrap_or(72.), float: placement, blocks, look, path: None, link: None })
    }
}

fn section_end<'a>(blocks: &mut Vec<FBlock>, section: SectionProps, masters: &mut Vec<Option<&'a El>>, master: Option<&'a El>) {
    if blocks.last().is_some_and(|block| matches!(block, FBlock::Grid(_))) {
        blocks.push(FBlock::paragraph(Para::default()));
    }
    if let Some(FBlock::Paragraph(para)) = blocks.last_mut() {
        if para.section.is_some() {
            if let Some(previous) = masters.last_mut() {
                *previous = master;
            }
        } else {
            masters.push(master);
        }
        para.section = Some(Box::new(section));
    }
}

fn image_float(element: &El) -> Option<Box<Float>> {
    let anchor = element.attr("text:anchor-type").unwrap_or("as-char");
    let x = attr_pt(element, "svg:x").unwrap_or_default();
    let y = attr_pt(element, "svg:y").unwrap_or_default();
    if anchor == "as-char" && x == 0. && y == 0. {
        return None;
    }
    let wrap = if anchor == "as-char" { Wrap::Inline } else { Wrap::Square };
    let page = if anchor == "page" { element.attr_u32("text:anchor-page-number").unwrap_or(0) } else { 0 };
    let (h_rel, v_rel) = if anchor == "page" { (Anchor::Page, Anchor::Page) } else { (Anchor::Column, Anchor::Paragraph) };
    Some(Box::new(Float { x, y, wrap, h_rel, v_rel, page, ..Float::default() }))
}

fn dimensions(inline: &Inline) -> (f32, f32) {
    match inline {
        Inline::Image(Img { w, h, .. }) | Inline::Shape { w, h, .. } | Inline::Group { w, h, .. } => (*w, *h),
        _ => (0., 0.),
    }
}

#[derive(Default)]
struct Whitespace {
    visible: bool,
    pending: Option<Fmt>,
}

impl Whitespace {
    fn characters(&mut self, para: &mut Para, format: &Fmt, input: &str) {
        for segment in input.split_inclusive([' ', '\t', '\r', '\n']) {
            let trimmed = segment.trim_end_matches([' ', '\t', '\r', '\n']);
            if !trimmed.is_empty() {
                self.flush(para, format);
                para.push_text(trimmed, format);
                self.visible = true;
            }
            if segment.len() != trimmed.len() && self.visible && self.pending.is_none() {
                self.pending = Some(format.clone());
            }
        }
    }

    fn flush(&mut self, para: &mut Para, _format: &Fmt) {
        if let Some(pending) = self.pending.take() {
            para.push_text(" ", &pending);
        }
    }

    fn add(&mut self, para: &mut Para, format: &Fmt, inline: Inline) {
        self.flush(para, format);
        para.inlines.push(inline);
        self.visible = true;
    }
}

fn fallback_preview() -> Option<Arc<Vec<u8>>> {
    use image::{ImageEncoder, codecs::png::PngEncoder};
    let mut pixels = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16 {
        for x in 0..16 {
            let grid = x % 4 == 0 || y % 4 == 0 || x == 15 || y == 15;
            pixels.extend(if grid { [80, 112, 86, 255] } else { [224, 240, 230, 255] });
        }
    }
    let mut data = Vec::new();
    PngEncoder::new(&mut data).write_image(&pixels, 16, 16, image::ExtendedColorType::Rgba8).ok()?;
    Some(Arc::new(data))
}

fn field_name(name: Option<&str>) -> Option<&str> {
    name.map(str::trim).filter(|value| {
        !value.is_empty() && value.len() <= 256 && value.chars().all(|c| !c.is_whitespace() && !c.is_control() && !matches!(c, '\\' | '"'))
    })
}

fn quote_field(value: &str) -> String {
    let value: String = value.chars().filter(|c| !c.is_control()).take(4096).collect();
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn table_formula(input: &str) -> Option<String> {
    let value = input.split_once(':').map_or(input, |(_, formula)| formula).trim().trim_start_matches('=').trim();
    if value.len() > 4096
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '<' | '>' | ':' | '(' | ')' | ';' | ',' | '$' | '+' | '-' | '*' | '/'))
    {
        return None;
    }
    if let Some((name, range)) = value.split_once(' ') {
        let range = range.trim().strip_prefix('<').and_then(|range| range.strip_suffix('>'))?;
        return Some(format!("={}({})", name.to_ascii_uppercase(), range.replace('$', "")));
    }
    Some(format!("={}", value.to_ascii_uppercase().replace(['$', '[', ']', '<', '>'], "").replace(';', ",")))
}

fn hidden_field(para: &mut Para, instr: String) {
    para.inlines.push(Inline::Field { instr, result: String::new(), fmt: Fmt::default(), locked: false });
}

fn repeat_cost(blocks: &[FBlock]) -> usize {
    // Charge for cloned storage, including nested text-object stories. Images share their bytes.
    let mut stack: Vec<_> = blocks.iter().collect();
    let mut cost = std::mem::size_of::<Cell>();
    while let Some(block) = stack.pop() {
        cost = cost.saturating_add(std::mem::size_of::<FBlock>());
        match block {
            FBlock::Grid(table) => stack.extend(table.rows.iter().flatten().flat_map(|cell| &cell.blocks)),
            FBlock::Paragraph(p) => {
                let mut spans: Vec<_> = p.inlines.iter().collect();
                while let Some(inline) = spans.pop() {
                    cost = cost.saturating_add(std::mem::size_of::<Inline>());
                    match inline {
                        Inline::Text(text, _) | Inline::Equation { linear: text, .. } => cost = cost.saturating_add(text.len()),
                        Inline::Field { instr, result, .. } => cost = cost.saturating_add(instr.len()).saturating_add(result.len()),
                        Inline::Note { blocks, .. } | Inline::Shape { blocks, .. } => stack.extend(blocks),
                        Inline::Comment { comment, .. } => stack.extend(&comment.blocks),
                        Inline::Group { members, .. } => spans.extend(members.iter().map(|member| &member.inline)),
                        _ => {}
                    }
                    if cost >= (32 << 20) {
                        return cost;
                    }
                }
            }
        }
        if cost >= (32 << 20) {
            return cost;
        }
    }
    cost
}
