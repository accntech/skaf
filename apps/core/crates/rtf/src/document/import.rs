use super::{
    MAX_TABLE_DEPTH,
    borders::{self, Edge},
    groups::{File, Group, Item},
};
use crate::{MAX_COLORS, MAX_FONT_NAME, MAX_FONTS, TextDecoder, Token, encoding};
use document_reader::{
    Align, Block, Blocks, CharProps, Comment, Document, InlineObject, ParaProps, Paragraph, PartKind, Revision, RevisionKind, Rgb, Row, SectionProps,
    Style, StyleKind, Table, TextColor,
    para::NoteKind,
    para_block,
    props::{LineSpacing, NumRef, Underline, VertAlign},
    section::SectionStart,
};
use std::{
    collections::{HashMap, btree_map::Entry},
    sync::Arc,
};

mod drawings;
mod lists;
mod tables;
use tables::Grid;

const MAX_STORIES: usize = 5_000;
const MAX_SECTIONS: usize = 10_000;
const MAX_LABEL: usize = 4096;
const MAX_STYLE_RULES: usize = 4096;

#[derive(Clone, Default)]
struct Scope {
    chr: CharProps,
    para: ParaProps,
    uc: usize,
    encoding: u16,
    font_page: Option<u16>,
    table: TableScope,
    line_twips: Option<i32>,
    line_multiple: bool,
    edge: Option<Edge>,
    char_author: i32,
    char_stamp: u32,
    para_author: i32,
    para_stamp: u32,
    ins: bool,
    del: bool,
    author: i32,
    delete_author: i32,
    stamp: u32,
    delete_stamp: u32,
}

#[derive(Clone, Copy)]
enum TableScope {
    Body { level: usize },
    Cell { level: usize },
}

impl Default for TableScope {
    fn default() -> Self {
        Self::Body { level: 0 }
    }
}

impl TableScope {
    fn level(self) -> usize {
        match self {
            Self::Body { level } | Self::Cell { level } => level,
        }
    }

    fn in_table(self) -> bool {
        matches!(self, Self::Cell { .. })
    }

    fn set_level(&mut self, level: usize) {
        *self = if self.in_table() { Self::Cell { level } } else { Self::Body { level } };
    }

    fn set_membership(&mut self, in_table: bool) {
        let level = self.level();
        *self = if in_table { Self::Cell { level } } else { Self::Body { level } };
    }
}

#[derive(Clone)]
struct Font {
    name: String,
    encoding: Option<u16>,
}

struct Story {
    body: Blocks,
    para: Paragraph,
    grid: Grid,
    nested: Vec<Grid>,
    mode: Mode,
    section: SectionProps,
    section_count: usize,
    column_index: Option<usize>,
    was_shape: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Body,
    Note(NoteKind),
    Other,
}

impl Story {
    fn new(mode: Mode, section: SectionProps) -> Self {
        Self {
            body: Vec::new(),
            para: Paragraph::new(),
            grid: Grid::default(),
            nested: Vec::new(),
            mode,
            section,
            section_count: 0,
            column_index: None,
            was_shape: false,
        }
    }

    fn active_grid(&mut self) -> &mut Grid {
        self.nested.last_mut().unwrap_or(&mut self.grid)
    }

    fn select_level(&mut self, state: &Scope, level: usize) {
        let wanted = level.clamp(1, MAX_TABLE_DEPTH) - 1;
        if wanted == self.nested.len() {
            return;
        }
        self.finish_para(state, false);
        while self.nested.len() > wanted {
            if let Some(mut child) = self.nested.pop() {
                let parent = self.active_grid();
                parent.open();
                child.flush(parent.cell_content());
            }
        }
        while self.nested.len() < wanted {
            self.active_grid().open();
            let mut child = Grid::default();
            child.neutral = self.grid.neutral;
            child.begin();
            self.nested.push(child);
        }
    }

    fn flush_tables(&mut self, state: &Scope) {
        self.select_level(state, 1);
        self.grid.flush(&mut self.body);
    }

    fn append(&mut self, text: &str, chr: &CharProps, state: &Scope) {
        if text.is_empty() {
            return;
        }
        if self.para.is_empty() && !state.table.in_table() {
            self.select_level(state, 1);
        }
        if self.para.is_empty() && !state.table.in_table() && !self.grid.is_open() {
            self.grid.flush(&mut self.body);
        }
        self.para.push_text(text, chr);
        self.was_shape = false;
    }

    fn finish_para(&mut self, state: &Scope, explicit: bool) {
        if !explicit && self.para.is_empty() {
            return;
        }
        self.para.props = state.para.clone();
        let para = para_block(std::mem::take(&mut self.para));
        if (state.table.in_table() || self.active_grid().is_open()) && matches!(self.mode, Mode::Body | Mode::Other) {
            self.active_grid().cell_content().push(para);
        } else {
            self.grid.flush(&mut self.body);
            self.body.push(para);
        }
    }

    fn break_section(&mut self, state: &Scope) {
        // A section mark terminates a paragraph even if the previous word
        // already ended one. The empty boundary is distinct when pasted.
        self.finish_para(state, !state.table.in_table() && self.mode == Mode::Body);
        self.flush_tables(state);
        if self.mode != Mode::Body || self.section_count >= MAX_SECTIONS - 1 {
            return;
        }
        if !self.body.last().is_some_and(|block| block.as_para().is_some_and(|p| p.section.is_none())) {
            self.body.push(para_block(Paragraph::new()));
        }
        if let Some(Block::Text(para)) = self.body.last_mut().map(Arc::make_mut) {
            para.section = Some(Box::new(self.section.clone()));
            self.section_count += 1;
        }
    }
}

struct Reader {
    doc: Document,
    default_font: Option<i32>,
    fonts: HashMap<i32, Font>,
    colors: Vec<Option<Rgb>>,
    styles: HashMap<i32, String>,
    char_styles: HashMap<i32, String>,
    numbers: HashMap<i32, u32>,
    authors: Vec<String>,
    revisions: HashMap<(RevisionKind, i32, u32), u32>,
    comment_key: u32,
    comment_author: String,
    comment_initials: String,
    pictures_dropped: usize,
    neutral: bool,
    image_bytes: usize,
    long_font_name: bool,
    long_style_name: bool,
    sections: SectionProps,
}

pub fn import(input: &[u8]) -> Result<Document, String> {
    let (mut document, _) = decode(input, false)?;
    document.ensure_nonempty();
    Ok(document)
}

pub(crate) fn decode(input: &[u8], neutral: bool) -> Result<(Document, usize), String> {
    let file = File::new(input)?;
    let root = file.root();
    let encoding = document_encoding(root);
    let mut reader = Reader {
        doc: Document::new(),
        default_font: Some(root.param("deff").unwrap_or(0)),
        fonts: HashMap::new(),
        colors: Vec::new(),
        styles: HashMap::new(),
        char_styles: HashMap::new(),
        numbers: HashMap::new(),
        authors: Vec::new(),
        revisions: HashMap::new(),
        comment_key: 0,
        comment_author: String::new(),
        comment_initials: String::new(),
        pictures_dropped: 0,
        neutral,
        image_bytes: 0,
        long_font_name: false,
        long_style_name: false,
        sections: default_page(root),
    };
    reader.tables(root, encoding);
    if reader.long_font_name {
        log::warn!("import: font names longer than {MAX_FONT_NAME} bytes are dropped; that text keeps the surrounding font");
    }
    if reader.long_style_name {
        log::warn!("import: style names longer than {MAX_FONT_NAME} bytes are cut short");
    }
    let mut state = Scope { uc: 1, encoding, font_page: reader.default_font_page(), ..Default::default() };
    let mut story = Story::new(Mode::Body, reader.sections.clone());
    story.grid.neutral = neutral;
    reader.visit(root, &mut state, &mut story, &mut TextDecoder::new(), 0);
    story.finish_para(&state, false);
    story.flush_tables(&state);
    reader.doc.body = story.body;
    reader.doc.last_section = story.section;
    Ok((reader.doc, reader.pictures_dropped))
}

fn points(arg: i32) -> f32 {
    arg.clamp(-31680, 31680) as f32 / 20.0
}

fn document_encoding(root: Group<'_>) -> u16 {
    root.param("ansicpg").and_then(|n| u16::try_from(n).ok()).unwrap_or_else(|| {
        if root.has("mac") {
            10000
        } else if root.has("pc") {
            437
        } else if root.has("pca") {
            850
        } else {
            1252
        }
    })
}

fn default_page(group: Group<'_>) -> SectionProps {
    let mut page = SectionProps::default();
    for (name, value) in group.words() {
        match name {
            "paperw" => page.page_w = points(value.unwrap_or(12240)).max(1.0),
            "paperh" => page.page_h = points(value.unwrap_or(15840)).max(1.0),
            "margl" => page.margin_left = points(value.unwrap_or(1800)),
            "margr" => page.margin_right = points(value.unwrap_or(1800)),
            "margt" => page.margin_top = points(value.unwrap_or(1440)),
            "margb" => page.margin_bottom = points(value.unwrap_or(1440)),
            "gutter" => page.gutter = points(value.unwrap_or(0)),
            _ => {}
        }
    }
    set_orientation(&mut page, group.has("landscape"));
    page
}

fn set_orientation(page: &mut SectionProps, landscape: bool) {
    page.landscape = landscape;
    if (page.page_w > page.page_h) != landscape {
        std::mem::swap(&mut page.page_w, &mut page.page_h);
    }
}

fn date(group: Group<'_>, word: &str) -> String {
    let get = |key, default| group.param(key).and_then(|n| u32::try_from(n).ok()).unwrap_or(default);
    if group.has("yr") {
        return crate::iso_date((get("yr", 1900), get("mo", 1).clamp(1, 12), get("dy", 1).clamp(1, 31), get("hr", 0).min(23), get("min", 0).min(59)));
    }
    group.param(word).and_then(|bits| crate::dttm_to_iso(bits as u32)).unwrap_or_default()
}

impl Reader {
    fn tables(&mut self, root: Group<'_>, encoding: u16) {
        self.doc.settings.even_odd_headers = root.has("facingp");
        if let Some(tab) = root.param("deftab") {
            self.doc.settings.default_tab = points(tab).max(1.0);
        }
        if let Some(fonts) = root.get("fonttbl") {
            self.read_fonts(fonts, encoding);
        }
        if let Some(colors) = root.get("colortbl") {
            let (mut rgb, mut set) = ([0; 3], false);
            for item in colors.items() {
                match item {
                    Item::Token(Token::Word { name, param: Some(v) }) => {
                        if let Some(i) = ["red", "green", "blue"].iter().position(|item| *item == name) {
                            rgb[i] = v.clamp(0, 255) as u8;
                            set = true;
                        }
                    }
                    Item::Token(Token::Text(bytes)) => {
                        for _ in bytes.iter().filter(|&&b| b == b';').take(MAX_COLORS - self.colors.len()) {
                            self.colors.push(set.then_some(Rgb(rgb[0], rgb[1], rgb[2])));
                            rgb = [0; 3];
                            set = false;
                        }
                    }
                    _ => {}
                }
                if self.colors.len() >= MAX_COLORS {
                    break;
                }
            }
        }
        if let Some(info) = root.get("info") {
            for part in info.groups() {
                let prop = match part.destination().0 {
                    "title" => &mut self.doc.core.title,
                    "author" => &mut self.doc.core.creator,
                    "subject" => &mut self.doc.core.subject,
                    "keywords" => &mut self.doc.core.keywords,
                    "comment" | "doccomm" => &mut self.doc.core.description,
                    "category" => &mut self.doc.core.category,
                    "operator" => &mut self.doc.core.last_modified_by,
                    "creatim" => {
                        self.doc.core.created = date(part, "");
                        continue;
                    }
                    "revtim" => {
                        self.doc.core.modified = date(part, "");
                        continue;
                    }
                    _ => continue,
                };
                *prop = part.string(encoding, MAX_LABEL).unwrap_or_default();
            }
        }
        if let Some(authors) = root.get("revtbl") {
            self.authors = authors
                .groups()
                .take(MAX_STYLE_RULES)
                .map(|group| group.string(encoding, MAX_LABEL).unwrap_or_default().trim_end_matches(';').to_owned())
                .collect();
        }
        if let Some(styles) = root.get("stylesheet") {
            self.read_styles(styles, encoding);
        }
        if let Some(name) = self.default_font.and_then(|id| self.fonts.get(&id)).map(|font| font.name.clone()) {
            let style = Arc::make_mut(&mut self.doc.styles);
            style.default_chr.font = Some(name.clone());
            style.default_chr.font_cs = Some(name);
        } else {
            let style = Arc::make_mut(&mut self.doc.styles);
            style.default_chr.font = None;
            style.default_chr.font_cs = None;
        }
        self.read_lists(root);
    }

    fn default_font_page(&self) -> Option<u16> {
        self.default_font.and_then(|id| self.fonts.get(&id)).and_then(|font| font.encoding)
    }

    fn read_fonts(&mut self, fonts: Group<'_>, encoding: u16) {
        for entry in fonts.groups().chain(fonts.flat_entries("f")).take(MAX_FONTS) {
            let Some(id) = entry.param("f") else { continue };
            let charset = entry.param("fcharset");
            let page = entry
                .param("cpg")
                .and_then(|arg| u16::try_from(arg).ok())
                .filter(|page| code_pages::is_text_code_page(*page))
                .or_else(|| charset.filter(|n| *n > 2).and_then(code_pages::charset_code_page));
            let Some(name) = entry.string(page.unwrap_or(encoding), MAX_FONT_NAME + 1) else {
                self.long_font_name = true;
                continue;
            };
            let name = name.trim().strip_suffix(';').unwrap_or(name.trim()).trim_end();
            if name.len() > MAX_FONT_NAME {
                self.long_font_name = true;
            } else if !name.is_empty() {
                let encoding = page.or_else(|| (charset == Some(2)).then_some(encoding::SYMBOL_PAGE));
                self.fonts.insert(id, Font { name: name.to_owned(), encoding });
            }
        }
    }

    fn read_styles(&mut self, styles: Group<'_>, encoding: u16) {
        let mut pending = Vec::new();
        for group in styles.groups().take(MAX_STYLE_RULES) {
            let Some((id, style_kind)) =
                group.param("s").map(|id| (id, StyleKind::Paragraph)).or_else(|| group.param("cs").map(|id| (id, StyleKind::Character)))
            else {
                continue;
            };
            let Some(name) = group.string(encoding, MAX_FONT_NAME + 1) else {
                self.long_style_name = true;
                continue;
            };
            let name = name.trim().trim_end_matches(';').trim();
            if name.is_empty() {
                continue;
            }
            let key = if id == 0 && style_kind == StyleKind::Paragraph {
                String::from("Normal")
            } else if let Some(level) = name.strip_prefix("Heading ").and_then(|s| s.parse::<u8>().ok()).filter(|n| (1..=9).contains(n)) {
                format!("Heading{level}")
            } else if matches!(name, "Title" | "Subtitle" | "Quote" | "Code") {
                name.to_owned()
            } else {
                format!("RTF{}{}", if style_kind == StyleKind::Character { "c" } else { "p" }, id)
            };
            if style_kind == StyleKind::Paragraph {
                self.styles.insert(id, key.clone());
            } else {
                self.char_styles.insert(id, key.clone());
            }
            let mut state = Scope::default();
            for (name, arg) in group.words() {
                self.format(name, arg, &mut state);
            }
            state.para.style = None;
            state.chr.style = None;
            pending.push((
                Style { id: key, name: name.into(), kind: style_kind, para: state.para, chr: state.chr, ..Default::default() },
                group.param("sbasedon"),
            ));
        }
        let target = Arc::make_mut(&mut self.doc.styles);
        for (mut style, parent) in pending {
            style.based_on = parent.and_then(|index| self.styles.get(&index)).filter(|id| *id != &style.id).cloned();
            if let Some(existing) = target.styles.iter_mut().find(|s| s.id == style.id) {
                *existing = style;
            } else {
                target.styles.push(style);
            }
        }
    }

    fn color(&self, index: i32) -> Option<Rgb> {
        self.colors.get(usize::try_from(index).ok()?).copied().flatten()
    }

    fn revision(&mut self, kind: RevisionKind, author: i32, stamp: u32) -> Option<u32> {
        let key = (kind, author, stamp);
        if self.revisions.len() >= 20_000 && !self.revisions.contains_key(&key) {
            return None;
        }
        Some(*self.revisions.entry(key).or_insert_with(|| {
            let generator = self.authors.get(author.max(0) as usize).cloned().unwrap_or_default();
            let id = self.doc.revisions.len() as u32;
            self.doc.revisions.push(Revision::new(kind, generator, crate::dttm_to_iso(stamp).unwrap_or_default()));
            id
        }))
    }

    fn with_revisions(&mut self, state: &Scope) -> CharProps {
        let mut chr = state.chr.clone();
        if state.ins {
            chr.ins = self.revision(RevisionKind::Insert, state.author, state.stamp);
        }
        if state.del {
            chr.del = self.revision(RevisionKind::Delete, state.delete_author, state.delete_stamp);
        }
        chr
    }

    fn append(&mut self, story: &mut Story, state: &Scope, text: &str) {
        if !text.is_empty() {
            let chr = self.with_revisions(state);
            story.append(text, &chr, state);
        }
    }

    fn para_points(&self, value: i32) -> f32 {
        if self.neutral { value as f32 / 20.0 } else { points(value) }
    }

    fn format(&self, name: &str, arg: Option<i32>, state: &mut Scope) {
        let value = arg.unwrap_or(0);
        let on = arg != Some(0);
        match name {
            name if name.starts_with("brdr") || name == "brsp" => {
                if let Some(edge) = Edge::parse(name) {
                    state.edge = Some(edge);
                    edge.get(state.para.borders.get_or_insert_with(Default::default))
                        .get_or_insert_with(|| document_reader::props::Border::single(0.5));
                } else if let Some(edge) = state.edge {
                    let edge = edge.get(state.para.borders.get_or_insert_with(Default::default));
                    let border = edge.get_or_insert_with(|| document_reader::props::Border::single(0.5));
                    borders::patch(name, value, self.color(value), border);
                }
            }
            "ansi" => state.encoding = 1252,
            "mac" => state.encoding = 10000,
            "pc" => state.encoding = 437,
            "pca" => state.encoding = 850,
            "ansicpg" => state.encoding = u16::try_from(value).unwrap_or(1252),
            "uc" => state.uc = value.clamp(0, 32) as usize,
            "f" | "af" => {
                let default_page = self.default_font_page().filter(|&page| page != encoding::SYMBOL_PAGE);
                if let Some(font) = self.fonts.get(&value) {
                    state.chr.font = Some(font.name.clone());
                    state.font_page = font.encoding.or(default_page);
                } else {
                    state.chr.font = None;
                    state.font_page = default_page;
                }
            }
            "plain" => {
                state.chr = CharProps::default();
                state.font_page = self.default_font_page();
                state.char_author = 0;
                state.char_stamp = 0;
            }
            "pard" => {
                state.para = ParaProps::default();
                state.table = TableScope::default();
                state.line_twips = None;
                state.edge = None;
                state.para_author = 0;
                state.para_stamp = 0;
            }
            "s" => state.para.style = self.styles.get(&value).cloned(),
            "cs" => state.chr.style = self.char_styles.get(&value).cloned(),
            "outlinelevel" => state.para.outline_level = Some(value.clamp(0, 9) as u8),
            "intbl" => state.table.set_membership(on),
            "b" => state.chr.bold = Some(on),
            "i" => state.chr.italic = Some(on),
            "fs" if value > 0 => state.chr.size = Some(value.min(3276) as f32 / 2.0),
            "afs" if value > 0 => state.chr.size_cs = Some(value.min(3276) as f32 / 2.0),
            "cf" => state.chr.color = self.color(value).map(TextColor::explicit),
            "highlight" | "chcbpat" => state.chr.shading = self.color(value),
            "strike" => state.chr.strike = Some(on),
            "striked" => state.chr.double_strike = Some(on),
            "ul" | "ulw" | "uldb" | "uld" | "uldash" | "ulwave" | "ulnone" => {
                state.chr.underline = Some(if !on || name == "ulnone" {
                    Underline::None
                } else {
                    match name {
                        "ulw" => Underline::Words,
                        "uldb" => Underline::Double,
                        "uld" => Underline::Dotted,
                        "uldash" => Underline::Dash,
                        "ulwave" => Underline::Wave,
                        _ => Underline::Single,
                    }
                });
            }
            "super" => state.chr.vert_align = Some(if on { VertAlign::Superscript } else { VertAlign::Baseline }),
            "sub" => state.chr.vert_align = Some(if on { VertAlign::Subscript } else { VertAlign::Baseline }),
            "nosupersub" => state.chr.vert_align = Some(VertAlign::Baseline),
            "up" | "dn" => state.chr.position = Some((if name == "dn" { -1.0 } else { 1.0 }) * value.clamp(-3168, 3168) as f32 / 2.0),
            "v" => state.chr.hidden = Some(on),
            "caps" => state.chr.caps = Some(on),
            "scaps" => state.chr.small_caps = Some(on),
            "expndtw" => state.chr.spacing = Some(points(value)),
            "kerning" => state.chr.kern = Some(value.clamp(0, 3276) as f32 / 2.0),
            "rtlch" => state.chr.rtl = Some(true),
            "ltrch" => state.chr.rtl = Some(false),
            "rtlpar" => state.para.bidi = Some(true),
            "ltrpar" => state.para.bidi = Some(false),
            "ql" => state.para.align = Some(if state.para.bidi == Some(true) { Align::Right } else { Align::Left }),
            "qr" => state.para.align = Some(if state.para.bidi == Some(true) { Align::Left } else { Align::Right }),
            "qd" => state.para.align = Some(Align::Distribute),
            "qj" => state.para.align = Some(Align::Justify),
            "qc" => state.para.align = Some(Align::Center),
            "li" | "lin" => state.para.indent_left = Some(self.para_points(value)),
            "ri" | "rin" => state.para.indent_right = Some(self.para_points(value)),
            "fi" => state.para.indent_first = Some(self.para_points(value)),
            "sb" => state.para.space_before = Some(self.para_points(value)),
            "sa" => state.para.space_after = Some(self.para_points(value)),
            "sl" | "slmult" => {
                if name == "sl" {
                    state.line_twips = Some(value);
                } else {
                    state.line_multiple = on;
                }
                state.para.line_spacing = state.line_twips.filter(|n| *n != 0).map(|n| {
                    if state.line_multiple {
                        LineSpacing::Multiple(n.unsigned_abs() as f32 / 240.0)
                    } else if n < 0 {
                        LineSpacing::fixed(points(n.saturating_neg()))
                    } else {
                        LineSpacing::minimum(points(n))
                    }
                });
            }
            "keep" => state.para.keep_lines = Some(on),
            "keepn" => state.para.keep_next = Some(on),
            "widctlpar" => state.para.widow_control = Some(on),
            "nowidctlpar" => state.para.widow_control = Some(false),
            "pagebb" => state.para.page_break_before = Some(on),
            "ls" => state.para.numbering = self.numbers.get(&value).map(|&num| NumRef::new(num, 0)),
            "ilvl" => {
                if let Some(list) = &mut state.para.numbering {
                    list.set_level(value.clamp(0, 8) as u8);
                }
            }
            "revised" => state.ins = on,
            "deleted" => state.del = on,
            "prauth" => state.para_author = value,
            "prdate" => state.para_stamp = value as u32,
            "crauth" => state.char_author = value,
            "crdate" => state.char_stamp = value as u32,
            "revauth" => state.author = value,
            "revauthdel" => state.delete_author = value,
            "revdttm" => state.stamp = value as u32,
            "revdttmdel" => state.delete_stamp = value as u32,
            _ => {}
        }
    }

    fn visit(&mut self, group: Group<'_>, initial: &mut Scope, story: &mut Story, _: &mut TextDecoder, depth: usize) {
        if depth >= 48 {
            return;
        }
        let mut text = String::new();
        let mut frames = vec![(group.items(), std::mem::take(initial), TextDecoder::new())];
        while let Some((items, state, decoder)) = frames.last_mut() {
            let Some(item) = items.next() else {
                decoder.finish_multibyte(&mut text);
                self.append(story, state, &text);
                text.clear();
                if frames.len() == 1 {
                    if let Some((_, state, _)) = frames.pop() {
                        *initial = state;
                    }
                } else {
                    frames.pop();
                }
                continue;
            };
            let page = state.font_page.unwrap_or(state.encoding);
            match item {
                Item::Token(Token::Text(raw)) => decoder.bytes(raw, page, &mut text),
                Item::Token(Token::Escape(crate::Escape::CodePage(byte))) => decoder.byte(byte, page, &mut text),
                Item::Token(Token::Escape(crate::Escape::Control(byte))) => {
                    if !decoder.skip()
                        && let Some(ch) = encoding::symbol(byte)
                    {
                        decoder.char(ch, &mut text);
                    }
                }
                Item::Token(Token::Word { name: "u", param: Some(unit) }) => decoder.unicode(unit, state.uc, &mut text),
                Item::Token(Token::Word { name, param }) => {
                    if matches!(name, "" | "par" | "sect" | "cell" | "row" | "nestcell" | "nestrow") {
                        decoder.finish(&mut text);
                    } else if decoder.skip() {
                        continue;
                    }
                    if let Some(ch) = encoding::special(name) {
                        decoder.char(ch, &mut text);
                    } else {
                        decoder.finish_multibyte(&mut text);
                        self.append(story, state, &text);
                        text.clear();
                        self.word(story, state, name, param);
                    }
                }
                Item::Group(child) => {
                    decoder.end_fallback();
                    decoder.finish_multibyte(&mut text);
                    self.append(story, state, &text);
                    text.clear();
                    if !self.group(child, story, state, depth + 1) {
                        let local = state.clone();
                        frames.push((child.items(), local, TextDecoder::new()));
                    }
                }
                _ => {}
            }
        }
    }

    fn word(&mut self, story: &mut Story, state: &mut Scope, name: &str, param: Option<i32>) {
        let value = param.unwrap_or(0);
        match name {
            "par" => {
                story.para.mark = self.with_revisions(state).unlinked();
                story.finish_para(state, true);
            }
            "sect" => {
                story.para.mark = self.with_revisions(state).unlinked();
                story.break_section(state);
            }
            "sectd" if story.mode == Mode::Body => {
                story.section = self.sections.clone();
                story.column_index = None;
            }
            "pard" => {
                story.active_grid().end_properties();
                self.format(name, param, state);
            }
            "itap" if matches!(story.mode, Mode::Body | Mode::Other) => {
                let level = value.clamp(0, MAX_TABLE_DEPTH as i32) as usize;
                story.select_level(state, level);
                state.table = if level > 0 { TableScope::Cell { level } } else { TableScope::default() };
                if level > 1 && !story.active_grid().is_open() {
                    story.active_grid().begin();
                }
            }
            "trowd" if matches!(story.mode, Mode::Body | Mode::Other) => {
                story.select_level(state, 1);
                story.finish_para(state, false);
                story.grid.begin();
                state.table.set_level(1);
            }
            "cell" | "row" | "nestcell" | "nestrow" if matches!(story.mode, Mode::Body | Mode::Other) => {
                let nested = name.starts_with("nest");
                let level = if nested { state.table.level().max(story.nested.len() + 1).max(2) } else { 1 };
                story.select_level(state, level);
                if story.active_grid().is_open() {
                    state.table.set_membership(true);
                    story.finish_para(state, false);
                    if name.ends_with("cell") {
                        story.active_grid().finish_cell();
                    } else {
                        story.active_grid().finish_row();
                        state.table.set_membership(nested);
                    }
                } else {
                    story.finish_para(state, false);
                }
            }
            "trhdr" | "trleft" | "trrh" | "trkeep" | "rtlrow" | "ltrrow" | "cellx" | "clvertalc" | "clvertalb" | "clvertalt" | "clvmgf"
            | "clvmrg" | "clcbpat" | "clmgf" | "clmrg" | "taprtl" | "tapltr" => story.active_grid().word(name, value, self.color(value)),
            "chftn" => {
                if let Mode::Note(kind) = story.mode {
                    let chr = self.with_revisions(state);
                    story.para.push_object(
                        InlineObject::NoteRef {
                            kind,
                            id: self.doc.parts.keys().next_back().copied().unwrap_or(0).saturating_add(1),
                            custom: String::new(),
                        },
                        &chr,
                    );
                }
            }
            "chpgn" if state.chr.hidden != Some(true) => {
                let chr = self.with_revisions(state);
                story.para.push_object(field(String::from("PAGE"), String::new(), false), &chr);
            }
            "pgwsxn" => story.section.page_w = points(value).max(1.0),
            "pghsxn" => story.section.page_h = points(value).max(1.0),
            "marglsxn" => story.section.margin_left = points(value),
            "margrsxn" => story.section.margin_right = points(value),
            "margtsxn" => story.section.margin_top = points(value),
            "margbsxn" => story.section.margin_bottom = points(value),
            "lndscpsxn" => set_orientation(&mut story.section, param != Some(0)),
            "headery" => story.section.header = points(value),
            "footery" => story.section.footer = points(value),
            "titlepg" => story.section.title_page = param != Some(0),
            "guttersxn" => story.section.gutter = points(value),
            "cols" => story.section.columns.count = value.clamp(1, 45) as u32,
            "colno" if story.mode == Mode::Body => {
                story.column_index = (1..=45).contains(&value).then_some(value.saturating_sub(1) as usize);
            }
            "colw" | "colsr" if story.mode == Mode::Body => {
                if let Some(index) = story.column_index.filter(|index| *index < story.section.columns.count as usize) {
                    let widths = &mut story.section.columns.widths;
                    if widths.len() <= index {
                        widths.resize(index + 1, (0., 0.));
                    }
                    if name == "colw" {
                        widths[index].0 = points(value);
                    } else {
                        widths[index].1 = points(value);
                    }
                }
            }
            "colsx" => story.section.columns.space = points(value),
            "linebetcol" => story.section.columns.separator = param != Some(0),
            "pgnrestart" => story.section.page_num_start = Some(1),
            "pgncont" => story.section.page_num_start = None,
            "pgnstarts" => story.section.page_num_start = u32::try_from(value).ok(),
            "pgndec" => story.section.page_num_format = document_reader::section::NumFormat::Decimal,
            "pgnucrm" => story.section.page_num_format = document_reader::section::NumFormat::UpperRoman,
            "pgnlcrm" => story.section.page_num_format = document_reader::section::NumFormat::LowerRoman,
            "pgnucltr" => story.section.page_num_format = document_reader::section::NumFormat::UpperLetter,
            "pgnlcltr" => story.section.page_num_format = document_reader::section::NumFormat::LowerLetter,
            "sbknone" => story.section.start = SectionStart::Continuous,
            "sbkpage" => story.section.start = SectionStart::NextPage,
            "sbkcol" => story.section.start = SectionStart::NextColumn,
            "sbkodd" => story.section.start = SectionStart::OddPage,
            "sbkeven" => story.section.start = SectionStart::EvenPage,
            "rtlsect" => story.section.rtl = true,
            "ltrsect" => story.section.rtl = false,
            _ if story.active_grid().border(name, value, self.color(value)) => {}
            _ => self.format(name, param, state),
        }
    }

    fn group(&mut self, group: Group<'_>, story: &mut Story, state: &mut Scope, depth: usize) -> bool {
        let (name, starred) = group.destination();
        let encoding = state.font_page.unwrap_or(state.encoding);
        match name {
            "fonttbl" | "colortbl" | "stylesheet" | "info" | "revtbl" | "listtable" | "listoverridetable" | "generator" | "listtext" | "pntext"
            | "pn" | "nonshppict" | "nonesttables" | "xmlopen" | "xmlclose" | "datastore" | "theme" => {}
            "nesttableprops" if matches!(story.mode, Mode::Body | Mode::Other) => {
                let level = group
                    .param("itap")
                    .map(|value| value.clamp(2, MAX_TABLE_DEPTH as i32) as usize)
                    .unwrap_or_else(|| (story.nested.len() + 1).max(2));
                story.select_level(state, level);
                story.finish_para(state, false);
                let grid = story.active_grid();
                let mut definition = Grid::default();
                definition.begin();
                for (name, arg) in group.words() {
                    let value = arg.unwrap_or_default();
                    let color = self.color(value);
                    if !definition.border(name, value, color) {
                        definition.word(name, value, color);
                    }
                }
                grid.finish_defined_row(definition);
            }
            "footnote" if story.mode == Mode::Body && self.doc.parts.len() < MAX_STORIES => {
                let (kind, part_kind) =
                    if group.has("ftnalt") { (NoteKind::Endnote, PartKind::Endnote) } else { (NoteKind::Footnote, PartKind::Footnote) };
                let blocks = self.substory(group, state, Mode::Note(kind), depth);
                let id = self.doc.add_part(part_kind, blocks);
                let chr = self.with_revisions(state);
                story.para.push_object(InlineObject::NoteRef { kind, id, custom: String::new() }, &chr);
            }
            "atrfstart" | "atrfend" if story.mode == Mode::Body => {
                if let Some(id) = group.string(encoding, 32).and_then(|t| t.trim().parse::<u32>().ok()).filter(|id| *id <= i32::MAX as u32) {
                    self.comment_key = id;
                    let marker = if name == "atrfstart" { InlineObject::CommentStart { id } } else { InlineObject::CommentEnd { id } };
                    let chr = self.with_revisions(state);
                    story.para.push_object(marker, &chr);
                }
            }
            "atnid" => self.comment_initials = group.string(encoding, MAX_FONT_NAME).unwrap_or_default(),
            "atnauthor" => self.comment_author = group.string(encoding, MAX_LABEL).unwrap_or_default(),
            "annotation" if story.mode == Mode::Body && self.doc.parts.len() < MAX_STORIES => {
                let key =
                    group.get("atnref").and_then(|g| g.string(encoding, 32)).and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(self.comment_key);
                let blocks = self.substory(group, state, Mode::Other, depth);
                let part = self.doc.add_part(PartKind::Comment, blocks);
                let date = group.get("atndate").map(|g| date(g, "atndate")).unwrap_or_default();
                let author = std::mem::take(&mut self.comment_author);
                let initials = std::mem::take(&mut self.comment_initials);
                if let Entry::Vacant(slot) = self.doc.comments.entry(key) {
                    slot.insert(Comment { author, initials, date, part, ..Default::default() });
                }
            }
            "bkmkstart" | "bkmkend" => {
                if let Some(label) = group.string(encoding, MAX_FONT_NAME).filter(|name| !name.trim().is_empty()) {
                    let name_value = label.trim().to_owned();
                    let marker = if name == "bkmkstart" {
                        InlineObject::BookmarkStart { name: name_value }
                    } else {
                        InlineObject::BookmarkEnd { name: name_value }
                    };
                    let chr = self.with_revisions(state);
                    story.para.push_object(marker, &chr);
                }
            }
            "header" | "headerl" | "headerr" | "headerf" | "footer" | "footerl" | "footerr" | "footerf" if story.mode == Mode::Body => {
                if self.doc.parts.len() < MAX_SECTIONS * 2 {
                    let header = name.starts_with("header");
                    let blocks = self.substory(group, state, Mode::Other, depth);
                    let id = self.doc.add_part(if header { PartKind::Header } else { PartKind::Footer }, blocks);
                    let map = if header { &mut story.section.headers } else { &mut story.section.footers };
                    match name.as_bytes().last() {
                        Some(b'f') => map.first = Some(id),
                        Some(b'l') => map.even = Some(id),
                        _ => map.default = Some(id),
                    }
                }
            }
            "oldcprops" | "oldpprops" => {
                let paragraph = name == "oldpprops";
                let mut old = state.clone();
                for (command, argument) in group.words() {
                    self.format(command, argument, &mut old);
                }
                let (author, stamp) = if paragraph {
                    (group.param("prauth").unwrap_or(state.para_author), group.param("prdate").map_or(state.para_stamp, |date| date as u32))
                } else {
                    (group.param("crauth").unwrap_or(state.char_author), group.param("crdate").map_or(state.char_stamp, |date| date as u32))
                };
                if let Some(rev) = self.revision(RevisionKind::Format, author, stamp) {
                    if paragraph {
                        state.para.fmt_change = document_reader::props::PropChange::boxed(rev, old.para.formatting());
                    } else {
                        state.chr.fmt_change = document_reader::props::PropChange::boxed(rev, old.chr.formatting());
                    }
                }
            }
            "field" => {
                if state.chr.hidden == Some(true) {
                    return true;
                }
                if let Some(result) = group.get("fldrslt") {
                    let instr = group.get("fldinst").and_then(|g| g.string(encoding, MAX_LABEL)).unwrap_or_default();
                    let mut next = state.clone();
                    let mut words = instr.split_ascii_whitespace();
                    let command = words.next().unwrap_or("").to_ascii_uppercase();
                    if command == "HYPERLINK" {
                        next.chr.link = document_reader::link::hyperlink_target(&instr)
                            .map(|url| url.replace("%22", "\""))
                            .filter(|url| document_reader::link::is_safe_href(url));
                    } else if matches!(command.as_str(), "PAGE" | "NUMPAGES" | "SECTION" | "SECTIONPAGES" | "PAGEREF")
                        && let Some(t) = result.string(encoding, MAX_LABEL)
                        && result.is_single_text_run()
                    {
                        let chr = self.with_revisions(state);
                        story.para.push_object(field(instr.trim().to_owned(), t, group.has("fldlock")), &chr);
                        return true;
                    }
                    self.visit(result, &mut next, story, &mut TextDecoder::new(), depth);
                }
            }
            "pict" => {
                if let Some(object) = self.picture(group) {
                    let chr = self.with_revisions(state);
                    story.para.push_object(object, &chr);
                } else {
                    self.pictures_dropped += 1;
                }
            }
            "object" => {
                if let Some(result) = group.get("result") {
                    self.visit(result, &mut state.clone(), story, &mut TextDecoder::new(), depth);
                } else {
                    self.pictures_dropped += 1;
                }
            }
            "shp" => {
                if let Some(shape) = self.shape(group, state, depth) {
                    let chr = self.with_revisions(state);
                    story.para.push_object(shape, &chr);
                    story.was_shape = true;
                } else if let Some(result) = group.get("shprslt") {
                    self.visit(result, &mut state.clone(), story, &mut TextDecoder::new(), depth);
                }
            }
            "shppict" | "shpgrp" => {
                self.visit(group, &mut state.clone(), story, &mut TextDecoder::new(), depth);
            }
            "defshp" if story.was_shape => {}
            "footnote" | "annotation" | "atnref" | "atndate" => {}
            _ if starred => {}
            _ => return false,
        }
        true
    }

    fn substory(&mut self, group: Group<'_>, state: &Scope, mode: Mode, depth: usize) -> Blocks {
        let mut story = Story::new(mode, self.sections.clone());
        let mut local = state.clone();
        local.para = ParaProps::default();
        local.table = TableScope::default();
        local.chr.link = None;
        self.visit(group, &mut local, &mut story, &mut TextDecoder::new(), depth);
        story.finish_para(&local, false);
        story.flush_tables(&local);
        if story.body.is_empty() {
            story.body.push(para_block(Paragraph::new()));
        }
        story.body
    }
}

fn field(instr: String, result: String, locked: bool) -> InlineObject {
    InlineObject::Field { instr, result, locked, dirty: false, code: false, form: String::new() }
}
