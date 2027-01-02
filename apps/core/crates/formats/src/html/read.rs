//! Build a document directly from a token stream without allocating a DOM.
//! Invalid nesting is repaired at block, row, and cell boundaries.
use super::{
    css::{Sheet, Style},
    entities::expand,
    lex::{Lexer, Tag, Token},
    table::{Grid, length},
};
use crate::model::{self, FBlock, Flow, Fmt, Inline, Kind, ListInfo, Para};
use std::{borrow::Cow, sync::Arc};

pub type ImageLoader<'a> = &'a dyn Fn(&str) -> Option<Arc<Vec<u8>>>;
const MAX_FRAMES: usize = 192;
const MAX_SOURCE: usize = 64 << 20;
const MAX_STRUCTURE: usize = 192 << 20;

pub fn parse(s: &str) -> Flow {
    best_effort(scan(s, None, false))
}

pub fn parse_with(s: &str, images: ImageLoader<'_>) -> Flow {
    best_effort(scan(s, Some(images), false))
}

fn best_effort((flow, limited): (Flow, bool)) -> Flow {
    if limited {
        log::warn!("HTML reader reached the document complexity limit");
    }
    flow
}

pub(super) fn document(s: &str, images: ImageLoader<'_>, page: bool) -> Result<Flow, String> {
    let (flow, limited) = scan(s, Some(images), page);
    if limited { Err("HTML input exceeds the source or structure limit".to_owned()) } else { Ok(flow) }
}
// HTML input preprocessing maps CR and CRLF to a single LF. Borrow the
// common LF-only case and never hold two copies of a large input.
fn line_endings(raw: &str) -> Cow<'_, str> {
    let Some((head, mut tail)) = raw.split_once('\r') else { return Cow::Borrowed(raw) };
    let mut text = String::with_capacity(raw.len());
    text.push_str(head);
    loop {
        text.push('\n');
        tail = tail.strip_prefix('\n').unwrap_or(tail);
        let Some((line, rest)) = tail.split_once('\r') else { break };
        text.push_str(line);
        tail = rest;
    }
    text.push_str(tail);
    Cow::Owned(text)
}

#[test]
fn html_line_endings_preserve_blank_lines_and_unicode() {
    assert!(matches!(line_endings("π\n"), Cow::Borrowed(_)));
    assert_eq!(line_endings("\r\nβ\r\r\n\nγ\r"), "\nβ\n\n\nγ\n");
}

fn scan(s: &str, images: Option<ImageLoader<'_>>, page: bool) -> (Flow, bool) {
    model::begin_import();
    let raw = &s[..s.floor_char_boundary(s.len().min(MAX_SOURCE))];
    let normalized = line_endings(raw);
    let mut input = Lexer::new(&normalized);
    let mut reader = Reader::new(page, images);
    while let Some(event) = input.next() {
        match event {
            Token::Text(text) => reader.text(&expand(text, false)),
            Token::End(name) => reader.close(&name),
            Token::Start(tag) => reader.open(tag, &mut input),
        }
        if reader.limited() {
            break;
        }
    }
    reader.finish();
    while !reader.frames.is_empty() {
        reader.pop();
    }
    let limited = s.len() > MAX_SOURCE || reader.limited();
    (reader.flow, limited)
}

struct Frame {
    name: String,
    style: Style,
}
#[derive(Default)]
enum InlineSpacing {
    #[default]
    Adjacent,
    AfterBreak,
    Pending(Fmt),
}

#[derive(Default)]
enum PreformattedStart {
    #[default]
    Continue,
    StripFirstBreak,
}

struct Reader<'a> {
    images: Option<ImageLoader<'a>>,
    page: bool,
    rules: Sheet,
    root: Style,
    frames: Vec<Frame>,
    flow: Flow,
    grids: Vec<Grid>,
    flattened: usize,
    cells: usize,
    used: usize,
    current: Option<Para>,
    spacing: InlineSpacing,
    page_break: bool,
    preformatted_start: PreformattedStart,
    item: Option<ListInfo>,
}

fn block(name: &str) -> bool {
    // Columns participate in table recovery, but do not delimit paragraphs.
    match name {
        "col" | "colgroup" => false,
        "address" | "article" | "aside" | "body" | "footer" | "header" | "main" | "nav" | "section" => true,
        "blockquote" | "center" | "div" | "p" | "pre" | "figure" | "figcaption" => true,
        "details" | "summary" | "fieldset" | "form" => true,
        "ol" | "ul" | "li" | "dl" | "dt" | "dd" => true,
        _ => matches!(name.as_bytes(), [b'h', b'1'..=b'6']) || structural(name),
    }
}

#[test]
fn heading_levels_and_table_boundaries_are_distinct_from_column_metadata() {
    for n in 1..=6 {
        assert!(block(&format!("h{n}")));
    }
    for tag in ["h", "h0", "h7", "h12", "hr", "span", "col", "colgroup"] {
        assert!(!block(tag), "{tag}");
    }
    for tag in ["table", "thead", "tfoot", "tbody", "tr", "td", "th", "caption"] {
        assert!(block(tag), "{tag}");
    }
}

fn group(name: &str) -> bool {
    matches!(name, "tbody" | "thead" | "tfoot" | "caption")
}
fn structural(name: &str) -> bool {
    matches!(name, "table" | "tr" | "td" | "th" | "col" | "colgroup") || group(name)
}

impl<'a> Reader<'a> {
    fn new(page: bool, images: Option<ImageLoader<'a>>) -> Self {
        Self {
            page,
            images,
            rules: Sheet::default(),
            root: Style::root(page),
            frames: vec![],
            flow: Flow::default(),
            grids: vec![],
            flattened: 0,
            cells: 0,
            used: 0,
            current: None,
            spacing: InlineSpacing::Adjacent,
            page_break: false,
            preformatted_start: PreformattedStart::Continue,
            item: None,
        }
    }
    fn limited(&self) -> bool {
        self.used > MAX_STRUCTURE || self.rules.exhausted() || self.current.as_ref().is_some_and(|p| p.inlines.len() > 262144)
    }
    fn style(&self) -> &Style {
        self.frames.last().map_or(&self.root, |frame| &frame.style)
    }
    fn inside(&self, name: &str) -> bool {
        self.frames.iter().rev().any(|f| f.name == name)
    }
    fn route(&mut self, block: FBlock) {
        self.used = self.used.saturating_add(size_of::<FBlock>());
        if let FBlock::Paragraph(p) = &block {
            self.used = self.used.saturating_add(p.inlines.capacity() * size_of::<Inline>());
        }
        if self.limited() {
            return;
        }
        if let Some(table) = self.grids.last_mut() {
            table.push(block);
        } else {
            self.flow.blocks.push(block);
        }
    }
    fn list_style(&self) -> Option<&Style> {
        self.frames.iter().rev().find(|f| matches!(&*f.name, "li" | "table" | "ul" | "ol")).filter(|f| f.name == "li").map(|f| &f.style)
    }
    fn paragraph(&mut self) -> &mut Para {
        let list_paint = self.list_style().map(Style::paragraph_shading);
        let frames = &self.frames;
        let root = &self.root;
        self.current.get_or_insert_with(|| {
            let mut para = Para::default();
            let style = frames.last().map_or(root, |f| &f.style);
            style.apply(&mut para);
            if let Some(shade) = list_paint
                && shade != style.paragraph_shading()
            {
                para.extra.get_or_insert_with(Default::default).shading = shade;
            }
            for f in frames.iter().rev() {
                match f.name.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        para.kind = Kind::Heading(f.name.as_bytes()[1] - b'0');
                        break;
                    }
                    "pre" => {
                        para.kind = Kind::Code;
                        break;
                    }
                    "blockquote" => {
                        para.kind = Kind::Quote;
                        break;
                    }
                    "td" | "th" => break,
                    _ => {}
                }
            }
            para.list = self.item.take();
            para.page_break = std::mem::take(&mut self.page_break);
            para
        })
    }
    fn finish(&mut self) {
        self.spacing = InlineSpacing::Adjacent;
        let Some(mut para) = self.current.take() else {
            return;
        };
        if para.kind != Kind::Code {
            while let Some(Inline::Text(s, _)) = para.inlines.last_mut() {
                s.truncate(s.trim_end_matches('\n').len());
                if !s.is_empty() {
                    break;
                }
                para.inlines.pop();
            }
            if para.inlines.is_empty() {
                return;
            }
            if let [Inline::Text(s, fmt)] = para.inlines.as_slice()
                && s == "\u{a0}"
            {
                para.mark = Some(Box::new(model::char_props(fmt)));
                para.inlines.clear();
            }
        }
        self.route(FBlock::paragraph(para));
    }
    fn pending_space(&mut self) {
        if matches!(self.spacing, InlineSpacing::Pending(_))
            && let InlineSpacing::Pending(fmt) = std::mem::take(&mut self.spacing)
        {
            self.paragraph().push_text(" ", &fmt);
        }
    }
    fn inline(&mut self, run: Inline) {
        self.pending_space();
        self.paragraph().inlines.push(run);
        self.spacing = InlineSpacing::Adjacent;
    }
    fn text(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        let mut fmt = self.style().fmt.clone();
        if let Some(list) = self.list_style()
            && list.paragraph_shading() != self.style().paragraph_shading()
        {
            fmt.background = fmt.background.or(self.style().paragraph_shading());
        }
        if self.style().pre {
            let first = matches!(std::mem::take(&mut self.preformatted_start), PreformattedStart::StripFirstBreak);
            let content = if first { value.strip_prefix('\n').unwrap_or(value) } else { value };
            if self.inside("pre") {
                for line in content.split_inclusive('\n') {
                    let (line, end) = line.strip_suffix('\n').map_or((line, false), |s| (s, true));
                    let p = self.paragraph();
                    if !line.is_empty() {
                        p.push_text(line, &fmt);
                    }
                    if end {
                        self.finish();
                    }
                    if self.limited() {
                        break;
                    }
                }
            } else if !content.is_empty() {
                self.paragraph().push_text(content, &fmt);
            }
            return;
        }
        let whitespace = |ch: char| matches!(ch, ' ' | '\t' | '\n' | '\x0c' | '\r');
        let body = value.trim_matches(whitespace);
        if body.is_empty() {
            if self.current.is_some() && matches!(self.spacing, InlineSpacing::Adjacent) {
                self.spacing = InlineSpacing::Pending(fmt);
            }
            return;
        }
        if value.starts_with(whitespace) && self.current.is_some() && matches!(self.spacing, InlineSpacing::Adjacent) {
            self.spacing = InlineSpacing::Pending(fmt.clone());
        }
        self.pending_space();
        let compact = if body.contains(['\n', '\t', '\r', '\x0c']) || body.contains("  ") {
            let mut buf = String::with_capacity(body.len());
            let mut blank = false;
            for ch in body.chars() {
                if whitespace(ch) {
                    if !blank {
                        buf.push(' ');
                    }
                    blank = true;
                } else {
                    buf.push(ch);
                    blank = false;
                }
            }
            Cow::Owned(buf)
        } else {
            Cow::Borrowed(body)
        };
        self.paragraph().push_text(&compact, &fmt);
        self.spacing = InlineSpacing::Adjacent;
        if value.ends_with(whitespace) {
            self.spacing = InlineSpacing::Pending(fmt);
        }
    }
    fn line_break(&mut self) {
        if self.current.is_none() {
            return;
        }
        self.pending_space();
        let fmt = self.style().fmt.clone();
        self.paragraph().push_text("\n", &fmt);
        self.spacing = InlineSpacing::AfterBreak;
    }
    fn pop(&mut self) {
        let Some(frame) = self.frames.pop() else {
            return;
        };
        let name = frame.name.as_str();
        if block(name) && !(matches!(name, "p" | "div") && self.list_style().is_some()) {
            self.finish();
        }
        self.page_break |= frame.style.break_after;
        match name {
            "li" => self.item = None,
            "colgroup" => {
                if let Some(grid) = self.grids.last_mut() {
                    grid.end_columns();
                }
            }
            "table" => {
                if let Some(grid) = self.grids.pop()
                    && let Some(t) = grid.finish(&mut self.cells)
                {
                    self.route(FBlock::table(t));
                }
            }
            "td" | "th" => {
                if let Some(t) = self.grids.last_mut() {
                    t.end_cell();
                }
            }
            "tr" => {
                if let Some(t) = self.grids.last_mut() {
                    t.end_row(&mut self.cells);
                }
            }
            _ if group(name) => {
                if let Some(t) = self.grids.last_mut() {
                    t.group_break(&mut self.cells);
                }
            }
            _ => {}
        }
    }
    fn unwind(&mut self, close: &[&str], fence: &[&str]) {
        for i in (0..self.frames.len()).rev() {
            let name = self.frames[i].name.as_str();
            if close.contains(&name) {
                while self.frames.len() > i {
                    self.pop();
                }
                break;
            }
            if fence.contains(&name) {
                break;
            }
        }
    }
    fn close(&mut self, name: &str) {
        if self.flattened > 0 && structural(name) {
            if name == "table" {
                self.flattened -= 1;
            }
            return;
        }
        if group(name) {
            // A stray section end still closes any implicit row and its open cell.
            self.unwind(&["tr"], &["table"]);
        }
        if name == "table" {
            self.unwind(&[name], &[]);
        } else {
            self.unwind(&[name], &["table"]);
        }
        if group(name)
            && let Some(t) = self.grids.last_mut()
        {
            t.group_break(&mut self.cells);
        }
    }
    fn open(&mut self, tag: Tag<'_>, input: &mut Lexer<'_>) {
        let name = tag.name.as_ref();
        match name {
            "style" | "title" | "script" | "textarea" | "noscript" | "template" | "iframe" | "object" | "select" => {
                if !tag.self_close {
                    let raw = input.raw(name);
                    if name == "style" {
                        self.rules.add(raw);
                    }
                    if name == "title" {
                        self.flow.meta.title = expand(raw, false).trim().to_owned();
                    }
                }
                return;
            }
            "meta" => {
                let value = tag.get("content").unwrap_or_default();
                let key = tag.get("name").unwrap_or_default().to_ascii_lowercase();
                let meta = &mut self.flow.meta;
                let target = match key.as_str() {
                    "author" | "creator" => &mut meta.author,
                    "description" => &mut meta.description,
                    "keywords" => &mut meta.keywords,
                    "subject" => &mut meta.subject,
                    "created" => &mut meta.created,
                    "title" => &mut meta.title,
                    _ => return,
                };
                value.clone_into(target);
                return;
            }
            "link" | "base" | "head" | "input" | "source" | "param" | "embed" | "area" | "track" | "basefont" => return,
            "br" => {
                self.line_break();
                return;
            }
            "wbr" => {
                self.text("\u{200b}");
                return;
            }
            "hr" => {
                self.finish();
                self.route(FBlock::paragraph(Para::new(Kind::Rule)));
                return;
            }
            "math" | "m:math" => {
                if !tag.self_close
                    && let Some((linear, display)) = equation(&tag, input)
                {
                    self.inline(Inline::Equation { linear, display });
                }
                return;
            }
            "ruby" => {
                if !tag.self_close {
                    self.guide(input);
                }
                return;
            }
            _ => {}
        }
        if name == "table" && (self.grids.len() >= model::MAX_DEPTH || self.flattened > 0 || self.frames.len() >= MAX_FRAMES - 4) {
            if !tag.self_close {
                self.flattened += 1;
            }
            return;
        }
        if self.flattened > 0 && structural(name) {
            return;
        }
        if matches!(name, "col" | "colgroup") {
            self.unwind(&["tr"], &["table"]);
            if let Some(grid) = self.grids.last_mut() {
                grid.group_break(&mut self.cells);
            }
        }
        if matches!(name, "tr" | "colgroup") || group(name) {
            self.unwind(&["colgroup"], &["table"]);
        }
        if block(name) {
            self.unwind(&["p"], &["table", "li", "td", "th"]);
            match name {
                "li" => self.unwind(&["li"], &["ol", "ul", "table"]),
                "dt" | "dd" => self.unwind(&["dt", "dd"], &["dl", "table"]),
                "td" | "th" => self.unwind(&["td", "th"], &["tr", "table"]),
                "tr" => self.unwind(&["tr"], &["table"]),
                _ if group(name) => {
                    self.unwind(&["tr"], &["table"]);
                    self.unwind(&["thead", "tbody", "tfoot", "caption"], &["table"]);
                }
                _ => {}
            }
            if matches!(name, "p" | "div") && self.list_style().is_some() {
                self.line_break();
            } else {
                self.finish();
            }
        }
        if self.frames.len() >= MAX_FRAMES {
            return;
        }
        let mut style = self.rules.compute(self.style(), name, |key| tag.get(key), self.page);
        if name == "a" && style.fmt.link.as_deref().is_some_and(|target| !document::link::is_safe_href(target)) {
            style.fmt.link = None;
        }
        if name == "img" {
            let alt = tag.get("alt").unwrap_or("");
            let src = tag.get("src").unwrap_or("");
            let bytes = if src.starts_with("data:") {
                model::data_uri(src).map(Arc::new)
            } else if src.is_empty() {
                None
            } else {
                self.images.and_then(|load| load(src))
            };
            if let Some(pic) = bytes.and_then(|bytes| model::make_img(bytes, length(&tag, &style, "width"), length(&tag, &style, "height"), alt)) {
                self.inline(Inline::Image(pic));
            } else {
                self.text(alt);
            }
            return;
        }
        if name == "col" {
            if let Some(t) = self.grids.last_mut() {
                t.column(&tag, &style);
            }
            return;
        }
        if style.break_before {
            self.finish();
            self.page_break = true;
        }
        if block(name) && style.pre {
            self.preformatted_start = PreformattedStart::StripFirstBreak;
        }
        match name {
            "table" => self.grids.push(Grid::new(&tag, &style)),
            "colgroup" => {
                if let Some(grid) = self.grids.last_mut() {
                    grid.start_columns(&tag, &style);
                }
            }
            "tr" => {
                if let Some(t) = self.grids.last_mut() {
                    t.start_row(&mut self.cells, length(&tag, &style, "height"));
                }
            }
            "td" | "th" => {
                if let Some(t) = self.grids.last_mut() {
                    t.start_cell(&tag, &style, &mut self.cells);
                }
            }
            _ if group(name) => {
                if let Some(t) = self.grids.last_mut() {
                    t.group_break(&mut self.cells);
                }
            }
            "li" => {
                let mut level = 0u8;
                let mut ordered = false;
                for frame in &self.frames {
                    if matches!(&*frame.name, "ol" | "ul") {
                        ordered = frame.name == "ol";
                        level = level.saturating_add(1);
                    }
                }
                self.item = Some(ListInfo { ordered, level: level.saturating_sub(1).min(8), start: 1, ..Default::default() });
            }
            "a" => {
                if let Some(key) = tag.get("id").or_else(|| tag.get("name"))
                    && !key.is_empty()
                    && key.len() <= model::MAX_LINK
                {
                    self.inline(Inline::Anchor(key.to_owned()));
                }
            }
            _ => {}
        }
        if name == "span" && self.page && style.get("margin").is_some() && style.spacing.after == Some(0.) {
            style.spacing.before = self.style().spacing.before;
            style.spacing.before_auto = self.style().spacing.before_auto;
        }
        self.frames.push(Frame { name: tag.name.into_owned(), style });
        if tag.self_close {
            self.pop();
        }
    }

    fn guide(&mut self, lexer: &mut Lexer<'_>) {
        #[derive(Clone, Copy)]
        enum RubyText {
            Base,
            Annotation,
        }

        enum Lane {
            Visible(RubyText),
            Fallback(RubyText),
        }

        impl Lane {
            fn destination(&mut self) -> &mut RubyText {
                match self {
                    Self::Visible(text) | Self::Fallback(text) => text,
                }
            }
        }

        let mut depth = 1usize;
        let mut lane = Lane::Visible(RubyText::Base);
        let mut base = String::new();
        let mut ruby = String::new();
        loop {
            let checkpoint = lexer.clone();
            match lexer.next() {
                Some(Token::Start(tag)) if block(&tag.name) => {
                    *lexer = checkpoint;
                    break;
                }
                Some(Token::End(name)) if block(&name) => {
                    *lexer = checkpoint;
                    break;
                }
                Some(Token::Start(tag)) => match &*tag.name {
                    "rt" => *lane.destination() = RubyText::Annotation,
                    "rp" => lane = Lane::Fallback(*lane.destination()),
                    "ruby" => depth += 1,
                    "script" | "style" => {
                        lexer.raw(&tag.name);
                    }
                    _ => {}
                },
                Some(Token::End(name)) => match &*name {
                    "ruby" => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    "rt" => *lane.destination() = RubyText::Base,
                    "rp" => lane = Lane::Visible(*lane.destination()),
                    _ => {}
                },
                Some(Token::Text(text)) => {
                    let dest = match lane {
                        Lane::Visible(RubyText::Base) => &mut base,
                        Lane::Visible(RubyText::Annotation) => &mut ruby,
                        Lane::Fallback(_) => continue,
                    };
                    dest.push_str(&expand(text, false));
                }
                None => break,
            }
        }
        if base.is_empty() {
            self.text(&ruby);
        } else if ruby.is_empty() {
            self.text(&base);
        } else {
            self.inline(Inline::Ruby { base, ruby, fmt: self.style().fmt.clone() });
        }
    }
}

fn equation(tag: &Tag<'_>, lexer: &mut Lexer<'_>) -> Option<(String, bool)> {
    use equations::mathml::{self, El, Item};
    let node = |tag: &Tag<'_>| El {
        name: mathml::local(&tag.name).to_owned(),
        attrs: ["encoding", "display", "mode", "mathvariant", "notation", "accent", "open", "close", "separators", "linethickness", "bevelled"]
            .into_iter()
            .filter_map(|k| tag.get(k).map(|v| (k.to_owned(), v.to_owned())))
            .collect(),
        children: Vec::new(),
    };
    let mut stack = vec![node(tag)];
    let mut skip = 0usize;
    let mut left = mathml::MAX_NODES;
    for token in lexer.by_ref() {
        match token {
            Token::End(name) if mathml::local(&name) == "math" => break,
            Token::Start(element) => {
                if skip != 0 || stack.len() >= 64 || left == 0 {
                    skip += usize::from(!element.self_close);
                    continue;
                }
                left -= 1;
                if element.self_close {
                    stack.last_mut()?.children.push(Item::El(node(&element)));
                } else {
                    stack.push(node(&element));
                }
            }
            Token::End(_) => {
                if skip > 0 {
                    skip -= 1;
                } else if stack.len() > 1 {
                    let child = stack.pop()?;
                    stack.last_mut()?.children.push(Item::El(child));
                }
            }
            Token::Text(text) if skip == 0 && left > 0 => {
                left -= 1;
                stack.last_mut()?.children.push(Item::Text(expand(text, false).into_owned()));
            }
            _ => {}
        }
    }
    while stack.len() > 1 {
        let child = stack.pop()?;
        stack.last_mut()?.children.push(Item::El(child));
    }
    mathml::read(&stack.pop()?)
}
