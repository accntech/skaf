//! A non-expanding reader for the text, layout and math subset of LaTeX.
//! Groups share the open paragraph. Environment state lives on a bounded stack.
use super::{
    MAX_SOURCE, latex_to_linear,
    model::{self, FBlock, Flow, Fmt, Inline, Kind, ListInfo, Para},
    source::Source,
    tabular,
};
use document_reader::{Align, Rgb};
use std::{cell::Cell, rc::Rc};
use unicode_normalization::char::compose;

// A small source can describe millions of empty blocks or different runs.
// Charge structural allocations and repeated metadata across all nested readers.
#[derive(Default)]
pub(super) struct Budget {
    used: Cell<usize>,
    pub(super) cells: Cell<usize>,
}
impl Budget {
    const LIMIT: usize = 128 << 20;
    fn charge(&self, bytes: usize) -> bool {
        self.used.set(self.used.get().saturating_add(bytes));
        !self.exhausted()
    }
    pub(super) fn exhausted(&self) -> bool {
        self.used.get() > Self::LIMIT
    }
}

const DEPTH: usize = 32;
const MAX_LABELS_AT_POSITION: usize = 64;
const MAX_PARAGRAPH_RUNS: usize = 1 << 18;

pub fn parse(source: &str) -> Flow {
    let (flow, limited) = checked(source);
    if limited || source.len() > MAX_SOURCE {
        log::warn!("LaTeX parser stopped at the document size or complexity limit");
    }
    flow
}
pub(super) fn checked(source: &str) -> (Flow, bool) {
    model::begin_import();
    let s = &source[..source.floor_char_boundary(MAX_SOURCE.min(source.len()))];
    if s.contains('\r') { document(&s.replace("\r\n", "\n").replace('\r', "\n")) } else { document(s) }
}
fn document(s: &str) -> (Flow, bool) {
    let mut session = Reader::new(s, 0, Rc::default());
    session.scan(s, Style::default(), 0);
    session.flush();
    (session.output, session.budget.exhausted())
}
pub(super) fn cell(s: &str, depth: usize, budget: &Rc<Budget>) -> Vec<FBlock> {
    let mut session = Reader::new(s, depth, budget.clone());
    session.scan(s, Style::default(), depth);
    session.flush();
    session.output.blocks
}

#[derive(Clone, Default)]
struct Style {
    fmt: Fmt,
    align: Option<Align>,
    quote: bool,
    list: Option<(u8, bool, bool)>,
}
#[derive(Default)]
enum EnvironmentDepth {
    #[default]
    Tracking,
    Skipping(std::num::NonZeroUsize),
}

#[derive(Default)]
struct Environments {
    stack: Vec<Style>,
    depth: EnvironmentDepth,
}

impl Environments {
    fn enter(&mut self, current: &mut Style, next: Style) {
        if self.stack.len() < DEPTH {
            self.stack.push(std::mem::replace(current, next));
        } else {
            let skipped = match self.depth {
                EnvironmentDepth::Tracking => std::num::NonZeroUsize::MIN,
                EnvironmentDepth::Skipping(count) => count.saturating_add(1),
            };
            self.depth = EnvironmentDepth::Skipping(skipped);
        }
    }

    fn leave(&mut self, current: &mut Style) {
        match self.depth {
            EnvironmentDepth::Skipping(count) => {
                self.depth = std::num::NonZeroUsize::new(count.get() - 1).map_or(EnvironmentDepth::Tracking, EnvironmentDepth::Skipping);
            }
            EnvironmentDepth::Tracking => {
                if let Some(outer) = self.stack.pop() {
                    *current = outer;
                }
            }
        }
    }
}

#[derive(Default)]
enum BookmarkSpace {
    #[default]
    Clear,
    Pending(Fmt),
    BeforeBookmark,
    BeforeBookmarkAndPending(Fmt),
}

impl BookmarkSpace {
    fn ordinary(&mut self, fmt: &Fmt) {
        if matches!(self, Self::Clear | Self::Pending(_)) {
            *self = Self::Pending(fmt.clone());
        }
    }

    fn explicit(&mut self, fmt: Fmt) {
        *self = match self {
            Self::Clear | Self::Pending(_) => Self::Pending(fmt),
            Self::BeforeBookmark | Self::BeforeBookmarkAndPending(_) => Self::BeforeBookmarkAndPending(fmt),
        };
    }

    fn take(&mut self) -> Option<Fmt> {
        match std::mem::take(self) {
            Self::Pending(fmt) | Self::BeforeBookmarkAndPending(fmt) => Some(fmt),
            Self::Clear | Self::BeforeBookmark => None,
        }
    }

    fn at_bookmark(&mut self) -> Option<Fmt> {
        if !matches!(self, Self::Pending(_) | Self::BeforeBookmarkAndPending(_)) {
            return None;
        }
        let fmt = self.take();
        *self = Self::BeforeBookmark;
        fmt
    }
}

#[derive(Default)]
struct Reader {
    output: Flow,
    paragraph: Para,
    seen: bool,
    labels_here: usize,
    space: BookmarkSpace,
    budget: Rc<Budget>,
    new_page: bool,
    headings: u8,
    nesting: usize,
    ended: bool,
}
impl Reader {
    fn new(source: &str, nesting: usize, budget: Rc<Budget>) -> Self {
        let headings = u8::from(source.contains("\\part{") || source.contains("\\part*{")) + u8::from(source.contains("\\chapter"));
        Self { headings, nesting, budget, ..Default::default() }
    }
    fn flush(&mut self) {
        self.labels_here = 0;
        self.space = BookmarkSpace::Clear;
        let mut p = std::mem::take(&mut self.paragraph);
        if self.seen || !p.inlines.is_empty() || p.kind == Kind::Rule {
            p.page_break = std::mem::take(&mut self.new_page);
            self.push(p);
        }
        self.seen = false;
    }
    fn push(&mut self, p: Para) {
        if self.budget.charge(size_of::<FBlock>() + p.inlines.capacity() * size_of::<Inline>()) {
            self.output.blocks.push(FBlock::paragraph(p));
        }
    }
    fn prepare(&mut self, style: &Style) {
        self.labels_here = 0;
        if !self.seen {
            self.paragraph.align = style.align;
            if style.quote && self.paragraph.kind == Kind::Normal {
                self.paragraph.kind = Kind::Quote;
            }
        }
        if let Some(fmt) = self.space.take() {
            self.paragraph.push_text(" ", &fmt);
        }
        self.seen = true;
    }
    fn emit(&mut self, s: &str, style: &Style) {
        if s.is_empty() {
            return;
        }
        self.prepare(style);
        self.paragraph.push_text(s, &style.fmt);
    }
    fn anchor(&mut self, name: &str) {
        if self.labels_here >= MAX_LABELS_AT_POSITION || name.is_empty() || name.len() > model::MAX_LINK {
            return;
        }
        // A space can occur on either side of the bookmark. Preserve its
        // order without looking back through preceding anchors.
        if let Some(fmt) = self.space.at_bookmark() {
            self.paragraph.push_text(" ", &fmt);
        }
        self.paragraph.inlines.push(Inline::Anchor(name.to_owned()));
        self.labels_here += 1;
    }
    fn equation(&mut self, math: &str, display: bool, style: &Style) {
        if display {
            self.flush();
        }
        self.prepare(style);
        self.paragraph.inlines.push(Inline::Equation { linear: latex_to_linear(math.trim()), display });
        if display {
            self.flush();
        }
    }
    fn scan(&mut self, src: &str, mut current: Style, depth: usize) {
        if depth >= DEPTH {
            // Do not build a stack or repeatedly search unclosed groups at the cap.
            let mut rest = Source(src);
            while let Some(c) = rest.next() {
                match c {
                    '\\' => {
                        rest.command();
                    }
                    '{' | '}' => {}
                    _ => self.emit(c.encode_utf8(&mut [0; 4]), &current),
                }
            }
            return;
        }
        let mut input = Source(src);
        let mut envs = Environments::default();
        while !input.0.is_empty() && !self.ended && !self.budget.exhausted() {
            if self.paragraph.inlines.len() >= MAX_PARAGRAPH_RUNS {
                self.budget.charge(Budget::LIMIT + 1);
                break;
            }
            let raw = input.0;
            let Some(c) = input.next() else { break };
            match c {
                ' ' | '\t' | '\n' => {
                    let mut lines = usize::from(c == '\n');
                    input.horizontal();
                    while input.eat("\n") {
                        lines += 1;
                        input.horizontal();
                    }
                    if lines > 1 {
                        self.flush();
                    } else if self.seen {
                        self.space.ordinary(&current.fmt);
                    }
                }
                '%' => {
                    input.until("\n");
                    input.horizontal();
                    if input.eat("\n") {
                        self.flush();
                    }
                }
                '{' => {
                    input.0 = raw;
                    if let Some(group) = input.group() {
                        self.scan(group, current.clone(), depth + 1);
                    }
                }
                '}' | '&' => {}
                '~' => self.emit("\u{a0}", &current),
                '$' => {
                    let display = input.eat("$");
                    self.equation(input.math(if display { "$$" } else { "$" }), display, &current);
                }
                '-' if input.eat("-") => self.emit(if input.eat("-") { "—" } else { "–" }, &current),
                '`' if input.eat("`") => self.emit("“", &current),
                '\'' if input.eat("'") => self.emit("”", &current),
                '\\' => {
                    let cmd = input.command();
                    let alpha = cmd.as_bytes().first().is_some_and(u8::is_ascii_alphabetic);
                    if alpha || cmd == "\\" {
                        input.eat("*");
                    }
                    if alpha || matches!(cmd, " " | "\n" | "\t") {
                        input.horizontal();
                        if cmd == "\n" || input.eat("\n") {
                            input.horizontal();
                            if input.0.starts_with('\n') {
                                // A control word consumes one line end, but not a paragraph break.
                                self.flush();
                            }
                        }
                    }
                    match cmd {
                        "begin" => {
                            let Some(env) = input.group() else {
                                continue;
                            };
                            if env.len() > 80 {
                                continue;
                            }
                            if env == "document" {
                                self.output.blocks.clear();
                                self.labels_here = 0;
                                self.paragraph = Para::default();
                                self.space = BookmarkSpace::Clear;
                                self.seen = false;
                                current = Style::default();
                                envs = Environments::default();
                                self.new_page = false;
                                continue;
                            }
                            self.flush();
                            if let Some(style) = self.begin(env, &mut input, &current) {
                                envs.enter(&mut current, style);
                            }
                        }
                        "end" => {
                            self.flush();
                            if input.group() == Some("document") {
                                self.ended = true;
                            }
                            envs.leave(&mut current);
                        }
                        _ => self.instruction(cmd, &mut input, &mut current, depth),
                    }
                }
                _ => {
                    input.take(input.text_tail());
                    self.emit(&raw[..raw.len() - input.0.len()], &current);
                }
            }
        }
    }
    fn begin(&mut self, name: &str, s: &mut Source<'_>, style: &Style) -> Option<Style> {
        let kind = name.trim_end_matches('*');
        let mut inner = style.clone();
        match kind {
            "itemize" | "enumerate" | "description" => {
                s.options(1);
                let level = style.list.map_or(0, |(n, _, _)| (n + 1).min(8));
                inner.list = Some((level, kind == "enumerate", kind == "description"));
            }
            "flushleft" => inner.align = Some(Align::Left),
            "flushright" => inner.align = Some(Align::Right),
            "center" => inner.align = Some(Align::Center),
            "quotation" | "quote" | "verse" => inner.quote = true,
            "abstract" => {
                self.emit("Abstract", &Style { align: Some(Align::Center), fmt: Fmt { bold: true, ..Fmt::default() }, ..Style::default() });
                self.flush();
                inner.quote = true;
            }
            "lemma" | "proof" | "theorem" | "corollary" | "definition" | "example" | "proposition" | "remark" => {
                let mut label = kind.to_owned();
                label[..1].make_ascii_uppercase();
                s.options(1);
                label.push_str(". ");
                let mut accent = style.clone();
                accent.fmt.bold = kind != "proof";
                accent.fmt.italic = kind == "proof";
                self.emit(&label, &accent);
            }
            "tabular" | "tabularx" | "longtable" | "tabulary" => {
                if name.ends_with('*') || matches!(kind, "tabularx" | "tabulary") {
                    s.group();
                }
                s.options(1);
                let columns = s.group().unwrap_or("");
                let body = s.until(&format!("\\end{{{name}}}"));
                if self.nesting < model::MAX_DEPTH && self.budget.cells.get() < model::MAX_TABLE_CELLS {
                    let table = tabular::grid(body, columns, self.nesting + 1, &self.budget);
                    if !table.rows.is_empty() {
                        self.output.blocks.push(FBlock::table(table));
                    }
                }
                return None;
            }
            "verbatim" | "Verbatim" | "lstlisting" | "minted" | "alltt" => {
                if kind != "verbatim" {
                    s.options(1);
                }
                if kind == "minted" {
                    s.group();
                }
                s.eat("\n");
                let body = s.until(&format!("\\end{{{name}}}"));
                for line in body.lines() {
                    if self.budget.exhausted() {
                        break;
                    }
                    self.push(Para::from_text(Kind::Code, line, Fmt { code: true, ..Fmt::default() }));
                }
                return None;
            }
            "equation" | "displaymath" | "math" | "multline" | "gather" | "eqnarray" | "align" | "alignat" | "flalign" => {
                let raw = s.until(&format!("\\end{{{name}}}"));
                let expr = raw.replace('&', " ").replace("\\\\", " ");
                self.equation(&expr, kind != "math", style);
                return None;
            }
            "minipage" => {
                s.options(3);
                s.group();
            }
            "figure" | "table" | "listing" | "wrapfigure" | "subfigure" => s.options(1),
            "comment" | "filecontents" => {
                s.until(&format!("\\end{{{name}}}"));
                return None;
            }
            _ => {}
        }
        Some(inner)
    }
    fn instruction(&mut self, cmd: &str, s: &mut Source<'_>, style: &mut Style, depth: usize) {
        if let Some(literal) = symbol(cmd) {
            self.emit(literal, style);
            return;
        }
        if let Some((modifier, standalone)) = accent(cmd) {
            let text = s.argument();
            let mut letters = text.chars();
            let Some(first) = letters.next() else {
                self.emit(standalone, style);
                return;
            };
            if let Some(ch) = compose(first, modifier) {
                self.emit(ch.encode_utf8(&mut [0; 4]), style);
            } else {
                self.emit(first.encode_utf8(&mut [0; 4]), style);
                self.emit(modifier.encode_utf8(&mut [0; 4]), style);
            }
            self.emit(letters.as_str(), style);
            return;
        }
        match cmd {
            "title" | "author" => {
                let raw = s.argument();
                let mut meta = Box::new(Reader::new(raw, self.nesting, self.budget.clone()));
                meta.scan(raw, Style::default(), depth + 1);
                meta.flush();
                let value = meta
                    .output
                    .blocks
                    .iter()
                    .filter_map(|b| match b {
                        FBlock::Paragraph(p) => Some(p.text()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                if cmd == "title" {
                    self.output.meta.title = value;
                } else {
                    self.output.meta.author = value;
                }
            }
            "maketitle" => {
                self.flush();
                let meta = &self.output.meta;
                if self.budget.charge(meta.title.len() + meta.author.len() + 2 * (size_of::<FBlock>() + 4 * size_of::<Inline>())) {
                    for (value, kind, align) in [(&meta.title, Kind::Title, None), (&meta.author, Kind::Normal, Some(Align::Center))] {
                        if !value.is_empty() {
                            let mut p = Para::from_text(kind, value.as_str(), Fmt::default());
                            p.align = align;
                            self.output.blocks.push(FBlock::paragraph(p));
                        }
                    }
                }
            }
            "part" | "chapter" | "section" | "subsection" | "subsubsection" | "paragraph" | "subparagraph" | "caption" => {
                self.flush();
                s.options(1);
                let mut inner = style.clone();
                if cmd == "caption" {
                    inner.align = Some(Align::Center);
                    inner.fmt.italic = true;
                } else {
                    let level = match cmd {
                        "part" => 1,
                        "chapter" => 1 + u8::from(self.headings == 2),
                        "section" => 1 + self.headings,
                        "subsection" => 2 + self.headings,
                        "subsubsection" => 3 + self.headings,
                        "paragraph" => 4 + self.headings,
                        _ => 5 + self.headings,
                    };
                    self.paragraph.kind = Kind::Heading(level.min(6));
                }
                self.scan(s.argument(), inner, depth + 1);
                self.flush();
            }
            "item" => {
                self.flush();
                let (level, ordered, description) = style.list.unwrap_or_default();
                self.paragraph.list = Some(ListInfo { ordered, level, ..ListInfo::default() });
                if let Some(tag) = s.optional() {
                    let mut label = style.clone();
                    label.fmt.bold |= description;
                    self.scan(tag, label.clone(), depth + 1);
                    self.space.explicit(label.fmt);
                    s.horizontal();
                }
            }
            "par" => self.flush(),
            "\\" | "newline" | "linebreak" => {
                s.options(1);
                s.horizontal();
                s.eat("\n");
                s.horizontal();
                self.space = BookmarkSpace::Clear;
                self.emit("\n", style);
            }
            " " | "\n" | "\t" | "and" => {
                if self.seen {
                    self.space.explicit(style.fmt.clone());
                }
            }
            "hrule" | "hrulefill" => {
                self.flush();
                self.paragraph.kind = Kind::Rule;
                self.flush();
            }
            "newpage" | "clearpage" | "cleardoublepage" | "pagebreak" => {
                s.options(1);
                self.flush();
                self.new_page = true;
            }
            "[" => self.equation(s.math("\\]"), true, style),
            "(" => self.equation(s.math("\\)"), false, style),
            "label" | "hypertarget" => self.anchor(s.argument()),
            "verb" => {
                if let Some(delim) = s.next() {
                    let mut inner = style.clone();
                    inner.fmt.code = true;
                    self.emit(s.until(delim.encode_utf8(&mut [0; 4])), &inner);
                }
            }
            "href" | "url" | "hyperlink" | "ref" | "eqref" | "pageref" | "autoref" | "hyperref" => {
                let raw = if cmd == "hyperref" { s.optional().unwrap_or("") } else { s.argument() };
                let dest = decode_target(raw);
                let mut linked = style.clone();
                linked.fmt.link = if matches!(cmd, "href" | "url") { model::kept_link(&dest) } else { model::kept_link(&format!("#{dest}")) };
                if matches!(cmd, "href" | "hyperlink" | "hyperref") {
                    self.scan(s.argument(), linked, depth + 1);
                } else {
                    self.emit(&dest, &linked);
                }
            }
            "cite" | "citep" | "citet" => {
                s.options(2);
                self.emit(&format!("[{}]", s.argument()), style);
            }
            "footnote" | "thanksnote" => {
                s.options(1);
                self.emit(" (", style);
                self.scan(s.argument(), style.clone(), depth + 1);
                self.emit(")", style);
            }
            "includegraphics" => {
                s.options(2);
                let mut inner = style.clone();
                inner.fmt.italic = true;
                self.emit(&format!("[Picture: {}]", s.argument()), &inner);
            }
            "centering" => style.align = Some(Align::Center),
            "raggedright" => style.align = Some(Align::Left),
            "raggedleft" => style.align = Some(Align::Right),
            "color" | "textcolor" | "colorbox" => {
                let space = s.optional().unwrap_or("");
                let value = color(space, s.argument());
                if cmd == "color" {
                    style.fmt.color = value;
                } else {
                    let mut inner = style.clone();
                    if cmd == "colorbox" {
                        inner.fmt.background = value;
                    } else {
                        inner.fmt.color = value;
                    }
                    self.scan(s.argument(), inner, depth + 1);
                }
            }
            "textbf" | "textit" | "textsl" | "texttt" | "emph" | "textnormal" | "textrm" | "textup" | "uline" | "underline" | "sout" | "st"
            | "textsuperscript" | "textsubscript" => {
                let mut inner = style.clone();
                font(&mut inner.fmt, cmd);
                self.scan(s.argument(), inner, depth + 1);
            }
            "bfseries" | "bf" | "itshape" | "it" | "slshape" | "sl" | "em" | "ttfamily" | "tt" | "normalfont" | "rm" | "rmfamily" | "upshape"
            | "mdseries" | "tiny" | "scriptsize" | "footnotesize" | "small" | "normalsize" | "large" | "Large" | "LARGE" | "huge" | "Huge" => {
                font(&mut style.fmt, cmd)
            }
            "def" | "gdef" | "edef" | "xdef" => {
                if let Some(i) = s.0.find('{') {
                    s.take(i);
                    s.group();
                } else {
                    s.0 = "";
                }
            }
            _ => skip_parameters(cmd, s),
        }
    }
}

fn color(space: &str, text: &str) -> Option<Rgb> {
    match space {
        "HTML" => model::parse_color(&format!("#{text}")),
        "RGB" | "rgb" => {
            let mut values = text.split(',');
            let mut component = || {
                let n = values.next()?.trim().parse::<f32>().ok()?;
                n.is_finite().then(|| (n * if space == "rgb" { 255. } else { 1. }).round() as u8)
            };
            Some(Rgb(component()?, component()?, component()?))
        }
        _ if text == "green" => Some(Rgb(0, 255, 0)),
        _ => model::parse_color(text),
    }
}
fn font(fmt: &mut Fmt, cmd: &str) {
    match cmd {
        "bfseries" | "bf" | "textbf" => fmt.bold = true,
        "itshape" | "it" | "slshape" | "sl" | "textit" | "textsl" => fmt.italic = true,
        "emph" | "em" => fmt.italic = !fmt.italic,
        "tt" | "ttfamily" | "texttt" => fmt.code = true,
        "uline" | "underline" => fmt.underline = true,
        "sout" | "st" => fmt.strike = true,
        "textsuperscript" => {
            fmt.sup = true;
            fmt.sub = false;
        }
        "textsubscript" => {
            fmt.sup = false;
            fmt.sub = true;
        }
        "upshape" | "textup" => fmt.italic = false,
        "mdseries" => fmt.bold = false,
        "rm" | "rmfamily" | "textrm" => fmt.code = false,
        "normalfont" | "textnormal" => {
            fmt.bold = false;
            fmt.italic = false;
            fmt.code = false;
        }
        _ => {
            fmt.size = Some(match cmd {
                "tiny" => 5.,
                "scriptsize" => 7.,
                "footnotesize" => 8.,
                "small" => 9.,
                "large" => 12.,
                "Large" => 14.4,
                "LARGE" => 17.28,
                "huge" => 20.74,
                "Huge" => 24.88,
                _ => 10.,
            })
        }
    }
}

fn skip_parameters(cmd: &str, s: &mut Source<'_>) {
    let (before, required, after) = match cmd {
        "providecommand" | "renewcommand" | "newcommand" | "newenvironment" | "renewenvironment" | "newtheorem" => {
            s.argument();
            s.options(2);
            s.group();
            if cmd.ends_with("environment") {
                s.group();
            }
            if cmd == "newtheorem" {
                s.options(1);
            }
            return;
        }
        "parbox" => (3, 1, 0),
        "makebox" | "framebox" => (2, 0, 0),
        "raisebox" => (0, 1, 2),
        "scalebox" | "newcounter" => (0, 1, 1),
        "rotatebox" | "documentclass" | "usepackage" | "RequirePackage" | "captionsetup" | "fancyhf" | "fancyhead" | "fancyfoot" | "include"
        | "input" | "marginpar" | "bibliography" | "bibitem" | "rule" => (1, 1, usize::from(cmd == "rule")),
        "resizebox" | "settowidth" | "settoheight" | "settodepth" | "setlength" | "addtolength" | "setcounter" | "addtocounter" | "fontsize"
        | "pdfstringdef" | "addtocontents" => (0, 2, 0),
        "addcontentsline" | "definecolor" | "providecolor" => (0, 3, 0),
        "date" | "thanks" | "hyphenation" | "addvspace" | "enlargethispage" | "selectlanguage" | "newlength" | "vspace" | "hspace" | "pagestyle"
        | "thispagestyle" | "pagenumbering" | "bibliographystyle" | "index" | "graphicspath" | "geometry" | "hypersetup" | "urlstyle" | "nocite"
        | "vskip" | "hskip" | "colorlet" | "linespread" | "markright" | "includeonly" | "documentstyle" | "lstset" | "hphantom" | "vphantom"
        | "phantom" | "cline" | "stepcounter" | "refstepcounter" | "setkeys" => (0, 1, 0),
        _ => (1, 0, 0),
    };
    s.options(before);
    for _ in 0..required {
        s.argument();
    }
    s.options(after);
}
fn symbol(cmd: &str) -> Option<&str> {
    Some(match cmd {
        "{" | "}" | "&" | "%" | "#" | "$" | "_" => cmd,
        "textbackslash" | "backslash" => "\\",
        "textbar" => "|",
        "textless" => "<",
        "textgreater" => ">",
        "textasciicircum" => "^",
        "textasciitilde" => "~",
        "ldots" | "dots" => "…",
        "TeX" => "TeX",
        "LaTeX" => "LaTeX",
        "space" => " ",
        "quad" => "\u{2003}",
        "qquad" => "\u{2003}\u{2003}",
        "," | "thinspace" => "\u{2009}",
        "textemdash" => "—",
        "textendash" => "–",
        "textbullet" => "•",
        "copyright" | "textcopyright" => "©",
        "textregistered" => "®",
        "texttrademark" => "™",
        "pounds" => "£",
        "euro" => "€",
        "S" => "§",
        "P" => "¶",
        "dag" => "†",
        "ddag" => "‡",
        "textquotedblleft" => "“",
        "textquotedblright" => "”",
        _ => return latin_letter(cmd),
    })
}

// TeX control words are case-sensitive. Mixed-case pairs are not aliases.
fn latin_letter(cmd: &str) -> Option<&'static str> {
    let pair = match cmd {
        "aa" | "AA" => ("å", "Å"),
        "ae" | "AE" => ("æ", "Æ"),
        "oe" | "OE" => ("œ", "Œ"),
        "o" | "O" => ("ø", "Ø"),
        "l" | "L" => ("ł", "Ł"),
        "ss" => return Some("ß"),
        "i" => return Some("ı"),
        "j" => return Some("ȷ"),
        _ => return None,
    };
    Some(if cmd.as_bytes()[0].is_ascii_uppercase() { pair.1 } else { pair.0 })
}

#[test]
fn latin_control_words_preserve_case() {
    let words = ["aa", "AA", "ae", "AE", "oe", "OE", "o", "O", "l", "L", "i", "j", "ss"];
    assert_eq!(words.into_iter().map(|word| symbol(word).unwrap()).collect::<String>(), "åÅæÆœŒøØłŁıȷß");
    assert!(["Aa", "aE", "SS", "I", "J"].into_iter().all(|word| symbol(word).is_none()));
}

fn accent(cmd: &str) -> Option<(char, &'static str)> {
    Some(match cmd {
        "`" => ('\u{300}', "`"),
        "'" => ('\u{301}', "´"),
        "^" => ('\u{302}', "^"),
        "~" => ('\u{303}', "~"),
        "=" => ('\u{304}', "¯"),
        "u" => ('\u{306}', "˘"),
        "." => ('\u{307}', "˙"),
        "\"" => ('\u{308}', "¨"),
        "r" => ('\u{30a}', "˚"),
        "H" => ('\u{30b}', "˝"),
        "v" => ('\u{30c}', "ˇ"),
        "d" => ('\u{323}', "."),
        "c" => ('\u{327}', "¸"),
        "k" => ('\u{328}', "˛"),
        "b" => ('\u{331}', "_"),
        _ => return None,
    })
}

fn decode_target(raw: &str) -> std::borrow::Cow<'_, str> {
    if !raw.contains('\\') {
        return raw.into();
    }
    let mut source = Source(raw);
    let mut output = String::with_capacity(raw.len());
    while let Some(ch) = source.next() {
        if ch != '\\' {
            output.push(ch);
            continue;
        }
        match source.command() {
            " " | "\n" | "\t" => {
                output.push(' ');
                source.0 = source.0.trim_start_matches([' ', '\t', '\n']);
            }
            token @ ("%" | "&" | "#" | "_") => output.push_str(token),
            token => {
                output.push('\\');
                output.push_str(token);
            }
        }
    }
    output.into()
}
