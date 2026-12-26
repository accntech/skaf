use std::{collections::HashMap, sync::Arc};

use markdown::{ParseOptions, mdast::Node};
use skaf_docs_reader_model::Align;

use crate::model::{self, Cell, FBlock, FTable, Flow, Fmt, Inline, Kind, ListInfo, Para};

use super::limits::Source;

pub type Refs = HashMap<String, Arc<str>>;

const MARKUP_DEPTH: usize = 64;
const TABLE_COLUMNS: usize = 63;
const TABLE_ROWS: usize = 32_767;
const DATA_URL_LIMIT: usize = 32 << 20;

fn source_line(node: &Node) -> usize {
    node.position().map_or(0, |position| position.start.line.saturating_sub(1))
}

fn defs(node: &Node, links: &mut Refs, pictures: &mut Refs, depth: usize) {
    if depth >= MARKUP_DEPTH {
        return;
    }
    if let Node::Definition(def) = node {
        if def.url.starts_with("data:") && def.url.len() <= DATA_URL_LIMIT {
            pictures.entry(def.identifier.clone()).or_insert_with(|| Arc::from(def.url.as_str()));
        }
        match model::kept_link(&def.url) {
            Some(link) => {
                links.entry(def.identifier.clone()).or_insert(link);
            }
            None => {
                links.entry(def.identifier.clone()).or_insert_with(|| Arc::from(""));
            }
        }
    }
    if let Some(children) = node.children() {
        for child in children {
            defs(child, links, pictures, depth + 1);
        }
    }
}

struct Output {
    blocks: Vec<FBlock>,
    lines: Option<Vec<usize>>,
    table_cells_left: usize,
}

impl Output {
    fn new(locate: bool) -> Self {
        Self { blocks: Vec::new(), lines: locate.then(Vec::new), table_cells_left: model::MAX_TABLE_CELLS }
    }

    fn push(&mut self, block: FBlock, line: usize) {
        self.blocks.push(block);
        if let Some(lines) = &mut self.lines {
            lines.push(line);
        }
    }
}

struct Reader<'a> {
    source: &'a Source<'a>,
    links: Refs,
    pictures: Refs,
}

impl<'a> Reader<'a> {
    fn new(source: &'a Source<'a>, node: &Node, mut links: Refs) -> Self {
        let mut pictures = Refs::new();
        defs(node, &mut links, &mut pictures, 0);
        Self { source, links, pictures }
    }

    fn blocks(&self, node: &Node, out: &mut Output, context: Context, depth: usize) {
        if depth >= MARKUP_DEPTH {
            return;
        }
        let line = source_line(node);
        match node {
            Node::Root(root) => {
                for child in &root.children {
                    self.blocks(child, out, context, depth + 1);
                }
            }
            Node::Paragraph(para) => self.paragraph(&para.children, out, context.kind(Kind::Normal), line),
            Node::Heading(heading) => self.paragraph(&heading.children, out, context.kind(Kind::Heading(heading.depth)), line),
            Node::Blockquote(quote) => {
                for child in &quote.children {
                    self.blocks(child, out, Context { quote: true, ..context }, depth + 1);
                }
            }
            Node::List(list) => {
                let level = context.list.map_or(0, |parent| parent.level.saturating_add(1)).min(8);
                let list_info = ListInfo { ordered: list.ordered, start: list.start.unwrap_or(1), level, ..ListInfo::default() };
                for item in &list.children {
                    let Node::ListItem(item_info) = item else { continue };
                    let mut marker = Some(list_info);
                    if let Some(checked) = item_info.checked {
                        let mut para = Para { list: marker.take(), ..Para::default() };
                        para.push_text(if checked { "[x] " } else { "[ ] " }, &Fmt::default());
                        if let Some(Node::Paragraph(first)) = item_info.children.first() {
                            self.inlines(&first.children, &Fmt::default(), &mut para, 0);
                        }
                        out.push(FBlock::paragraph(para), source_line(item));
                    }
                    for (i, child) in item_info.children.iter().enumerate() {
                        if i == 0 && item_info.checked.is_some() && matches!(child, Node::Paragraph(_)) {
                            continue;
                        }
                        let start = out.blocks.len();
                        let nested = matches!(child, Node::List(_));
                        let item_context = Context { list: Some(list_info), ..context };
                        self.blocks(child, out, item_context, depth + 1);
                        if !nested {
                            for block in &mut out.blocks[start..] {
                                if let FBlock::Paragraph(para) = block {
                                    para.list = marker.take();
                                    para.item = para.list.is_none().then_some(level);
                                }
                            }
                        }
                    }
                    if let Some(list) = marker {
                        out.push(FBlock::paragraph(Para { list: Some(list), ..Para::default() }), source_line(item));
                    }
                }
            }
            Node::Code(code) => {
                let offset = node.position().map_or(0, |position| position.start.offset);
                let fenced = self.source.text.as_bytes().get(offset).is_some_and(|b| matches!(b, b'`' | b'~'));
                for (n, text) in self.source.restore(&code.value).split('\n').enumerate() {
                    let mut para = Para { kind: Kind::Code, ..Para::default() };
                    para.push_text(text, &Fmt::default());
                    out.push(FBlock::paragraph(para), line + usize::from(fenced) + n);
                }
            }
            Node::ThematicBreak(_) => out.push(FBlock::paragraph(Para { kind: Kind::Rule, ..Para::default() }), line),
            Node::Table(table) => {
                let columns = table.align.len().clamp(1, TABLE_COLUMNS);
                let allowance = TABLE_ROWS.min(out.table_cells_left / columns);
                if table.align.len() > TABLE_COLUMNS || table.children.len() > allowance {
                    model::dropped(model::Dropped::TableCells);
                }
                if allowance == 0 {
                    return;
                }
                let mut rows = Vec::new();
                for (row_index, row) in table.children.iter().take(allowance).enumerate() {
                    let Node::TableRow(row) = row else { continue };
                    let mut cells = Vec::with_capacity(columns);
                    for col in 0..columns {
                        let align = match table.align.get(col) {
                            Some(markdown::mdast::AlignKind::Left) => Some(Align::Left),
                            Some(markdown::mdast::AlignKind::Center) => Some(Align::Center),
                            Some(markdown::mdast::AlignKind::Right) => Some(Align::Right),
                            _ => None,
                        };
                        let mut para = Para { align, ..Para::default() };
                        if let Some(Node::TableCell(cell)) = row.children.get(col) {
                            self.inlines(&cell.children, &Fmt::default(), &mut para, 0);
                        }
                        cells.push(Cell { blocks: vec![FBlock::paragraph(para)], header: row_index == 0, ..Cell::default() });
                    }
                    rows.push(cells);
                }
                out.table_cells_left -= rows.len() * columns;
                out.push(FBlock::table(FTable { rows, ..FTable::default() }), line);
            }
            Node::Html(html) => {
                let html = crate::html::parse(&self.source.restore(&html.value));
                for (n, block) in html.blocks.into_iter().enumerate() {
                    out.push(block, line.saturating_add(n));
                }
            }
            _ => {}
        }
    }

    fn paragraph(&self, children: &[Node], out: &mut Output, kind: Kind, line: usize) {
        let mut para = Para { kind, ..Para::default() };
        self.inlines(children, &Fmt::default(), &mut para, 0);
        out.push(FBlock::paragraph(para), line);
    }

    fn inlines(&self, nodes: &[Node], base: &Fmt, para: &mut Para, depth: usize) {
        if depth >= MARKUP_DEPTH {
            return;
        }
        let mut fmt = base.clone();
        let mut html = Vec::new();
        for (index, node) in nodes.iter().enumerate() {
            match node {
                Node::Text(text) => {
                    for (i, line) in self.source.restore(&text.value).split('\n').enumerate() {
                        if i > 0 {
                            para.push_text(" ", &fmt);
                        }
                        para.push_text(line, &fmt);
                    }
                }
                Node::InlineCode(code) => para.push_text(&self.source.restore(&code.value), &Fmt { code: true, ..fmt.clone() }),
                Node::Break(_) => para.push_text("\n", &fmt),
                Node::Emphasis(e) => self.inlines(&e.children, &Fmt { italic: true, ..fmt.clone() }, para, depth + 1),
                Node::Strong(s) => self.inlines(&s.children, &Fmt { bold: true, ..fmt.clone() }, para, depth + 1),
                Node::Delete(d) => self.inlines(&d.children, &Fmt { strike: true, ..fmt.clone() }, para, depth + 1),
                Node::Link(link) => {
                    let target = model::kept_link(&link.url);
                    self.inlines(&link.children, &Fmt { link: target, ..fmt.clone() }, para, depth + 1);
                }
                Node::LinkReference(link) => {
                    let target = self.links.get(&link.identifier).filter(|target| !target.is_empty()).cloned();
                    self.inlines(&link.children, &Fmt { link: target, ..fmt.clone() }, para, depth + 1);
                }
                Node::Image(img) => image(&img.alt, &img.url, &fmt, para),
                Node::ImageReference(img) => {
                    let src = self.pictures.get(&img.identifier).or_else(|| self.links.get(&img.identifier));
                    image(&img.alt, src.map_or("", |s| s.as_ref()), &fmt, para);
                }
                Node::Html(tag) => {
                    if let Some(Node::Html(end)) = nodes.get(index + 1)
                        && end.value.trim_end_matches('>').trim_end().eq_ignore_ascii_case("</a")
                        && let Some(name) = anchor_name(&tag.value)
                    {
                        para.inlines.push(Inline::Anchor(name));
                    } else {
                        inline_tag(&tag.value, &mut fmt, &mut html, para);
                    }
                }

                _ => {}
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Context {
    list: Option<ListInfo>,
    quote: bool,
}

impl Context {
    fn kind(self, ordinary: Kind) -> Kind {
        if self.quote { Kind::Quote } else { ordinary }
    }
}

fn image(alt: &str, src: &str, fmt: &Fmt, para: &mut Para) {
    if src.len() <= DATA_URL_LIMIT
        && let Some(bytes) = model::data_uri(src)
        && let Some(mut image) = model::make_img(bytes, None, None, alt)
    {
        image.link = fmt.link.as_deref().map(str::to_owned);
        para.inlines.push(Inline::Image(image));
    } else {
        para.push_text(alt, fmt);
    }
}

fn anchor_name(tag: &str) -> Option<String> {
    const MAX_TAG_BYTES: usize = 2048;
    let attrs = tag.strip_prefix('<')?.strip_suffix('>')?;
    if attrs.len() > MAX_TAG_BYTES || !matches!(attrs.as_bytes(), [b'a' | b'A', second, ..] if second.is_ascii_whitespace()) {
        return None;
    }

    let mut attrs = attrs[1..].trim_start();
    while !attrs.is_empty() {
        let name_end = attrs.find(|ch: char| ch.is_ascii_whitespace() || ch == '=').unwrap_or(attrs.len());
        let key = &attrs[..name_end];
        attrs = attrs[name_end..].trim_start();
        let Some(value) = attrs.strip_prefix('=') else { continue };
        let value = value.trim_start();
        let (value, remaining) = match value.as_bytes().first() {
            Some(b'\'' | b'"') => {
                let quote = char::from(*value.as_bytes().first()?);
                value[1..].split_once(quote)?
            }
            _ => {
                let end = value.find(char::is_whitespace).unwrap_or(value.len());
                value.split_at(end)
            }
        };
        if key.eq_ignore_ascii_case("id") || key.eq_ignore_ascii_case("name") {
            return (!value.is_empty()).then(|| crate::html::unescape(value));
        }
        attrs = remaining.trim_start();
    }
    None
}

fn inline_tag(markup: &str, fmt: &mut Fmt, stack: &mut Vec<(String, Fmt)>, para: &mut Para) {
    let tag = markup.trim_matches(['<', '>']).trim();
    let closing = tag.starts_with('/');
    let name = tag.trim_start_matches('/').split(|ch: char| ch == '/' || ch.is_ascii_whitespace()).next().unwrap_or("").to_ascii_lowercase();
    if name == "br" && !closing {
        para.push_text("\n", fmt);
        return;
    }
    if closing {
        if let Some(index) = stack.iter().rposition(|(open, _)| *open == name) {
            *fmt = stack.swap_remove(index).1;
            stack.truncate(index);
        }
        return;
    }
    if stack.len() >= MARKUP_DEPTH || tag.ends_with('/') {
        return;
    }
    let saved = fmt.clone();
    match name.as_str() {
        "b" | "strong" => fmt.bold = true,
        "i" | "em" => fmt.italic = true,
        "code" => fmt.code = true,
        "s" | "del" | "strike" => fmt.strike = true,
        "u" => fmt.underline = true,
        "sup" => fmt.sup = true,
        "sub" => fmt.sub = true,
        _ => return,
    }
    stack.push((name, saved));
}

fn tree(source: &str) -> Option<Node> {
    let mut options = ParseOptions::gfm();
    options.constructs.gfm_autolink_literal = false;
    options.constructs.gfm_footnote_definition = false;
    options.constructs.gfm_label_start_footnote = false;
    markdown::to_mdast(source, &options).ok()
}

pub(super) fn read(text: &str, locate: bool) -> (Flow, Vec<usize>) {
    model::begin_import();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = Output::new(locate);
    let source = Source::new(text);
    if let Some(node) = tree(&source.text) {
        Reader::new(&source, &node, Refs::new()).blocks(&node, &mut out, Context::default(), 0);
    }
    if out.blocks.is_empty() {
        out.push(FBlock::paragraph(Para::default()), 0);
    }
    (Flow { blocks: out.blocks, ..Flow::default() }, out.lines.unwrap_or_default())
}

pub fn parse_inlines(s: &str, base: &Fmt, depth: usize, refs: &Refs) -> Vec<Inline> {
    if depth >= MARKUP_DEPTH {
        return vec![Inline::Text(s.to_owned(), base.clone())];
    }
    let mut source = String::from("x ");
    source.push_str(s);
    for (key, target) in refs {
        if key.contains(['\r', '\n', '[', ']']) || target.contains(['\r', '\n', '<', '>']) {
            continue;
        }
        source.push_str("\n\n[");
        source.push_str(key);
        source.push_str("]: <");
        source.push_str(target);
        source.push('>');
    }
    let source = Source::new(&source);
    let Some(node) = tree(&source.text) else { return vec![Inline::Text(s.to_owned(), base.clone())] };
    let reader = Reader::new(&source, &node, refs.clone());
    let mut para = Para::default();
    if let Some(Node::Paragraph(parsed)) = node.children().and_then(|children| children.first()) {
        reader.inlines(&parsed.children, base, &mut para, depth);
    }
    if let Some(Inline::Text(text, _)) = para.inlines.first_mut() {
        let prefix_len = if text.starts_with("x ") { 2 } else { 1 };
        text.drain(..prefix_len.min(text.len()));
        if text.is_empty() {
            para.inlines.remove(0);
        }
    }
    para.inlines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_underlines_preserve_heading_text_and_line_numbers() {
        for eol in ["\n", "\r", "\r\n"] {
            let source = ["a", "=", "=", "A", "="].join(eol);
            let (flow, lines) = read(&source, true);
            assert_eq!(lines, [0, 2]);
            let [FBlock::Paragraph(first), FBlock::Paragraph(second)] = flow.blocks.as_slice() else { panic!("expected two headings") };
            assert!(matches!(first.kind, Kind::Heading(1)));
            assert!(matches!(second.kind, Kind::Heading(1)));
            assert_eq!(first.text(), "a");
            assert!(second.text().starts_with('=') && second.text().ends_with('A'));
        }
        let (flow, lines) = read("a\n---\n---\nA\n==", true);
        assert_eq!(lines, [0, 2, 3]);
        assert!(matches!(&flow.blocks[1], FBlock::Paragraph(p) if matches!(p.kind, Kind::Rule)));
        assert_eq!(Source::new("~~~\na\n=\n=\n~~~").text, "~~~\na\n=\n=\n~~~");
    }

    #[test]
    fn tables_share_the_remaining_cell_allowance() -> Result<(), String> {
        let source = Source::new("| A | B |\n| - | - |\n| 1 | 2 |\n\n| C | D |\n| - | - |\n\nAfter.");
        let tree = tree(&source.text).ok_or_else(|| "invalid test Markdown".to_owned())?;
        let mut result = Output::new(true);
        result.table_cells_left = 5;
        Reader::new(&source, &tree, Refs::new()).blocks(&tree, &mut result, Context::default(), 0);
        assert_eq!(result.table_cells_left, 1);
        assert_eq!(result.lines.as_deref(), Some([0, 7].as_slice()));
        assert!(matches!(&result.blocks[..], [FBlock::Grid(table), FBlock::Paragraph(para)] if table.rows.len() == 2 && para.text() == "After."));
        Ok(())
    }
}
