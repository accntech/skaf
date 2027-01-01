//! Serialize the document flow to HTML and clipboard fragments.

use std::fmt::Write;

use document_reader::{Align, Document, Rgb};

use crate::model::{self, FBlock, Flow, FlowOpts, Kind, Para};

mod inline;
mod table;

const CHARSET: &str = "<meta charset=\"utf-8\">";
const STYLESHEET: &str = concat!(
    "<style>\n",
    "body{font-family:Aptos,Calibri,'Segoe UI',Arial,sans-serif;font-size:12pt;line-height:1.15;max-width:48em;margin:2em auto;padding:0 1em}\n",
    "table{border-collapse:collapse;margin:0.5em 0}\n",
    "blockquote{margin:0.5em 2em;font-style:italic;color:#404040}\n",
    "pre{background:#f5f5f5;padding:0.5em;font-family:'Courier New',monospace;font-size:10pt}\n",
    "</style>\n"
);

fn document_flow(doc: &Document) -> Flow {
    model::from_doc_with(doc, FlowOpts { paras: true, ..Default::default() })
}

pub fn export(doc: &Document) -> String {
    export_flow(&document_flow(doc), doc.styles.default_chr.lang.as_deref().unwrap_or("en"))
}

pub fn export_fragment(doc: &Document) -> String {
    let mut html = CHARSET.to_owned();
    blocks(&mut html, &document_flow(doc).blocks, 0, true);
    html
}

pub fn export_flow(flow: &Flow, lang: &str) -> String {
    let mut html = String::from("<!DOCTYPE html>\n<html lang=\"");
    escaped(&mut html, lang);
    let _ = write!(html, "\">\n<head>\n{CHARSET}\n<meta name=\"generator\" content=\"Skaf Docs\">\n<title>");
    escaped(&mut html, &flow.meta.title);
    html.push_str("</title>\n");
    let metadata = &flow.meta;
    for (name, value) in
        [("author", &metadata.author), ("description", &metadata.description), ("keywords", &metadata.keywords), ("subject", &metadata.subject)]
    {
        if !value.is_empty() {
            let _ = write!(html, "<meta name=\"{name}\" content=\"");
            escaped(&mut html, value);
            html.push_str("\">\n");
        }
    }
    html.push_str(STYLESHEET);
    html.push_str("</head>\n<body>\n");
    blocks(&mut html, &flow.blocks, 0, false);
    html.push_str("</body>\n</html>\n");
    html
}

pub fn inlines_html(inlines: &[model::Inline]) -> String {
    let mut html = String::new();
    inline::append(&mut html, inlines, false);
    html
}

fn escaped(html: &mut String, value: &str) {
    if value.bytes().any(|b| matches!(b, b'&' | b'<' | b'>' | b'"' | 0x0c | 0x0e)) {
        html.push_str(&super::esc(value));
    } else {
        html.push_str(value);
    }
}

struct Style<'a> {
    html: &'a mut String,
    open: bool,
}

impl<'a> Style<'a> {
    fn new(html: &'a mut String) -> Self {
        Self { html, open: false }
    }

    fn property(&mut self, name: &str) -> &mut String {
        self.html.push_str(if self.open { ";" } else { " style=\"" });
        self.open = true;
        self.html.push_str(name);
        self.html.push(':');
        self.html
    }

    fn set(&mut self, name: &str, value: &str) {
        self.property(name).push_str(value);
    }

    fn point(&mut self, name: &str, number: f32, fixed: bool) {
        let html = self.property(name);
        if fixed {
            let _ = write!(html, "{number:.2}");
        } else {
            let value = format!("{number:.2}");
            html.push_str(value.trim_end_matches('0').trim_end_matches('.'));
        }
        html.push_str("pt");
    }

    fn color(&mut self, name: &str, Rgb(r, g, b): Rgb) {
        let _ = write!(self.property(name), "#{r:02X}{g:02X}{b:02X}");
    }

    fn finish(self) {
        if self.open {
            self.html.push('"');
        }
    }
}

fn alignment(align: Option<Align>) -> Option<&'static str> {
    match align? {
        Align::Center => Some("center"),
        Align::Right => Some("right"),
        Align::Justify | Align::Distribute => Some("justify"),
        Align::Left => None,
    }
}

#[derive(PartialEq, Eq)]
struct ParagraphStyle {
    align: Option<&'static str>,
    breaks_page: bool,
    background: Option<Rgb>,
}

impl ParagraphStyle {
    fn new(para: &Para) -> Self {
        Self { align: alignment(para.align), breaks_page: para.page_break, background: para.extra.as_deref().and_then(|extra| extra.shading) }
    }

    fn write(&self, html: &mut String, para: &Para, spacing: bool) {
        let mut style = Style::new(html);
        if let Some(align) = self.align {
            style.set("text-align", align);
        }
        if spacing {
            let space = &para.spacing;
            for (name, amount) in [
                ("margin-top", space.before),
                ("margin-right", space.right),
                ("margin-bottom", space.after),
                ("margin-left", space.left),
                ("text-indent", space.first),
            ] {
                let Some(amount) = amount.filter(|n| n.is_finite()) else { continue };
                let centered = (amount * 100.0).round() / 100.0;
                let points = if centered.is_finite() { centered + 0.0 } else { amount };
                if name != "text-indent" || points != 0.0 {
                    style.point(name, points, false);
                }
            }
        }
        if self.breaks_page {
            style.set("break-before", "page");
            style.set("page-break-before", "always");
        }
        if let Some(color) = self.background {
            style.color("background-color", color);
        }
        style.finish();
    }
}

fn paragraph(html: &mut String, para: &Para, spacing: bool) {
    let tag = match para.kind {
        Kind::Heading(n) => ["h1", "h2", "h3", "h4", "h5", "h6"][usize::from(n.clamp(1, 6) - 1)],
        Kind::Title => "h1",
        Kind::Rule => {
            html.push_str("<hr>");
            return;
        }
        _ => "p",
    };
    html.push('<');
    html.push_str(tag);
    ParagraphStyle::new(para).write(html, para, spacing);
    html.push('>');
    let content = html.len();
    inline::append(html, &para.inlines, false);
    if tag == "p" && content == html.len() {
        html.push_str("&nbsp;");
    }
    let _ = write!(html, "</{tag}>");
}

fn blocks(html: &mut String, source: &[FBlock], depth: usize, spacing: bool) {
    let mut index = 0;
    while let Some(block) = source.get(index) {
        match block {
            FBlock::Paragraph(para) if para.list.is_some() => index = list(html, source, index),
            FBlock::Paragraph(para) if matches!(para.kind, Kind::Code | Kind::Quote) => {
                index += paragraph_group(html, &source[index..], para);
            }
            FBlock::Paragraph(para) => {
                paragraph(html, para, spacing);
                html.push('\n');
                index += 1;
            }
            FBlock::Grid(table) => {
                if depth < model::MAX_DEPTH {
                    table::append(html, table, depth + 1);
                }
                index += 1;
            }
        }
    }
}

fn paragraph_group(html: &mut String, source: &[FBlock], first: &Para) -> usize {
    let style = ParagraphStyle::new(first);
    let code = first.kind == Kind::Code;
    if code {
        html.push_str("<pre");
        style.write(html, first, false);
        html.push_str("><code>");
    } else {
        html.push_str("<blockquote>\n");
    }
    let mut consumed = 0;
    for block in source {
        let FBlock::Paragraph(para) = block else { break };
        if para.list.is_some() || para.kind != first.kind || (code && ParagraphStyle::new(para) != style) {
            break;
        }
        if code {
            if consumed > 0 {
                html.push('\n');
            }
            inline::append(html, &para.inlines, true);
        } else {
            paragraph(html, para, false);
            html.push('\n');
        }
        consumed += 1;
    }
    html.push_str(if code { "</code></pre>\n" } else { "</blockquote>\n" });
    consumed
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListKind {
    Ordered,
    Unordered,
}

#[derive(Clone, Copy)]
enum ItemSlot {
    AwaitingItem,
    InItem,
}

struct ListLevel {
    kind: ListKind,
    item: ItemSlot,
}

impl ListLevel {
    fn start(kind: ListKind, html: &mut String) -> Self {
        html.push_str(match kind {
            ListKind::Ordered => "<ol>",
            ListKind::Unordered => "<ul>",
        });
        Self { kind, item: ItemSlot::AwaitingItem }
    }

    fn in_item(&self) -> bool {
        matches!(self.item, ItemSlot::InItem)
    }

    fn open_parent_item(&mut self, html: &mut String) {
        if !self.in_item() {
            html.push_str("<li>");
            self.item = ItemSlot::InItem;
        }
    }

    fn start_next_item(&mut self, html: &mut String) {
        if self.in_item() {
            html.push_str("</li>\n");
        }
        self.item = ItemSlot::InItem;
        html.push_str("<li");
    }

    fn close(self, html: &mut String) {
        if self.in_item() {
            html.push_str("</li>");
        }
        html.push_str(match self.kind {
            ListKind::Ordered => "</ol>",
            ListKind::Unordered => "</ul>",
        });
    }
}

fn list(html: &mut String, source: &[FBlock], start: usize) -> usize {
    let mut parents: Vec<ListLevel> = Vec::new();
    let mut index = start;
    while let Some(FBlock::Paragraph(para)) = source.get(index) {
        let order = para.list.map(|entry| if entry.ordered { ListKind::Ordered } else { ListKind::Unordered });
        let Some(level) = para.list.map(|entry| entry.level).or_else(|| model::continues_list(source, index)) else { break };
        let depth = usize::from(level.min(8)) + 1;
        while parents.len() > depth {
            if let Some(level) = parents.pop() {
                level.close(html);
            }
        }

        match order {
            Some(kind) => {
                if parents.len() == depth
                    && parents.last().is_some_and(|entry| entry.kind != kind)
                    && let Some(level) = parents.pop()
                {
                    level.close(html);
                }
                while parents.len() < depth {
                    if let Some(parent) = parents.last_mut() {
                        parent.open_parent_item(html);
                    }
                    parents.push(ListLevel::start(kind, html));
                }
                let Some(level) = parents.last_mut() else { break };
                level.start_next_item(html);
                ParagraphStyle::new(para).write(html, para, false);
                html.push('>');
                inline::append(html, &para.inlines, false);
            }
            None if parents.len() == depth && parents.last().is_some_and(ListLevel::in_item) => paragraph(html, para, false),
            None => break,
        }
        index += 1;
    }
    for level in parents.into_iter().rev() {
        level.close(html);
    }
    html.push('\n');
    index
}
