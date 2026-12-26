use std::{cell::Cell as LocalCell, sync::Arc};

use skaf_docs_reader_model::{
    Align, Rgb, SectionProps,
    chart::ChartSpec,
    connector::ConnEnd,
    control::ContentControl,
    fill::Fill,
    freeform::Freeform,
    line_dash::LineDash,
    para::{Float, InlineObject, ShapeKind, ruby_raise},
    props::{Borders, CharProps, Highlight, LineSpacing, ParaProps, PictureRepeat, TextDirection, TextVert, VAlign},
    section::NumFormat,
};

pub const CODE_STYLE: &str = "Code";
pub const MONO_FONT: &str = "Courier New";
pub const MAX_DEPTH: usize = 8;
pub const MAX_GROUP_DEPTH: usize = 8;
pub const MAX_FONT_NAME: usize = 256;
pub const MAX_LINK: usize = 8192;
pub const MAX_TABLE_CELLS: usize = 262_144;
pub const RUBY_BASE_SIZE: f32 = 10.5;
pub(crate) const RUN_TEXT_BUDGET: usize = 64 << 20;

thread_local! {
    static WARNINGS: LocalCell<u8> = const { LocalCell::new(0) };
}

/// Each class keeps an independent first-occurrence flag. Avoid formatting
/// or allocating a message until the first warning in this import.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dropped(u8);
#[allow(non_upper_case_globals, reason = "These warning names are shared with the format adapters.")]
impl Dropped {
    pub const Font: Self = Self(1);
    pub const Link: Self = Self(2);
    pub const RunStrings: Self = Self(4);
    pub const StyleName: Self = Self(8);
    pub const Spaces: Self = Self(16);
    pub const TableCells: Self = Self(32);
    pub fn reported(self) -> bool {
        WARNINGS.get() & self.0 != 0
    }
    fn report(self) {
        if self.reported() {
            return;
        }
        WARNINGS.set(WARNINGS.get() | self.0);
        match self {
            Self::Font => log::warn!("import: skipping font names longer than {MAX_FONT_NAME} bytes"),
            Self::Link => log::warn!("import: skipping links longer than {MAX_LINK} bytes"),
            Self::RunStrings => log::warn!("import: link and font storage reached {RUN_TEXT_BUDGET} bytes, later runs lose them"),
            Self::StyleName => log::warn!("import: truncating style names longer than {MAX_FONT_NAME} bytes"),
            Self::Spaces => log::warn!("import: no space expansion budget remains"),
            Self::TableCells => log::warn!("import: no table cell budget remains"),
            _ => {}
        }
    }
}

pub fn begin_import() {
    WARNINGS.set(0);
}
pub fn dropped(kind: Dropped) {
    kind.report();
}

fn bounded(value: &str, limit: usize, warning: Dropped) -> Option<Arc<str>> {
    if value.len() <= limit {
        Some(value.into())
    } else {
        dropped(warning);
        None
    }
}

pub fn kept_font(name: &str) -> Option<Arc<str>> {
    bounded(name, MAX_FONT_NAME, Dropped::Font)
}

pub fn kept_link(target: &str) -> Option<Arc<str>> {
    bounded(target, MAX_LINK, Dropped::Link)
}

/// A stream of paragraph and table records, with portable document metadata.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flow<S = String> {
    pub blocks: Vec<FBlock>,
    pub meta: Meta<S>,
}

/// Importers store their own strings. An export can instead refer to the
/// document properties directly for its entire encoding pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta<S = String> {
    pub title: S,
    pub author: S,
    pub subject: S,
    pub keywords: S,
    pub description: S,
    pub created: S,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FBlock<P = Box<Para>, T = Box<FTable>> {
    Paragraph(P),
    Grid(T),
}
impl FBlock {
    pub fn paragraph(p: Para) -> Self {
        Self::Paragraph(Box::new(p))
    }
    pub fn table(t: FTable) -> Self {
        Self::Grid(Box::new(t))
    }
    pub fn as_ref(&self) -> FBlock<&Para, &FTable> {
        match self {
            Self::Paragraph(p) => FBlock::Paragraph(p.as_ref()),
            Self::Grid(t) => FBlock::Grid(t.as_ref()),
        }
    }
}

#[test]
fn moving_a_flow_does_not_copy_inline_paragraph_storage() {
    assert!(std::mem::size_of::<FBlock>() <= 2 * std::mem::size_of::<usize>());
}

/// Pick the information a target format can express.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlowOpts {
    pub fields: bool,
    pub boxes: bool,
    pub notes: bool,
    pub comments: bool,
    pub chars: bool,
    pub paras: bool,
    pub cell_paragraph_margins: bool,
    pub tracked: bool,
    pub lists: bool,
    pub numbering: bool,
    pub numbered_headings: bool,
    pub highlights: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Para {
    pub kind: Kind,
    pub list: Option<ListInfo>,
    pub item: Option<u8>,
    pub inlines: Vec<Inline>,
    pub align: Option<Align>,
    pub rtl: bool,
    pub page_break: bool,
    pub keep_next: bool,
    pub spacing: Spacing,
    pub borders: Option<Borders>,
    pub section: Option<Box<SectionProps>>,
    pub mark: Option<Box<CharProps>>,
    pub mark_ins: Option<Box<RevMark>>,
    pub mark_del: Option<Box<RevMark>>,
    pub fmt_change: Option<Box<FmtChange<Para>>>,
    pub extra: Option<Box<ParaProps>>,
    pub kept: Option<Arc<str>>,
    pub wrap: Option<Box<(Vec<Arc<str>>, u32)>>,
    pub index: Option<Box<(Arc<str>, usize)>>,
    pub group: Option<Box<Group>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Normal,
    Heading(u8),
    Title,
    Code,
    Quote,
    Rule,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spacing {
    pub before: Option<f32>,
    pub after: Option<f32>,
    pub before_auto: bool,
    pub after_auto: bool,
    pub line: Option<LineSpacing>,
    pub left: Option<f32>,
    pub right: Option<f32>,
    pub first: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub id: Option<(u32, u32)>,
    pub links: Vec<(String, bool)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fmt {
    pub font: Option<Arc<str>>,
    pub size: Option<f32>,
    pub color: Option<Rgb>,
    pub background: Option<Rgb>,
    pub highlight: Option<Highlight>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    pub sup: bool,
    pub sub: bool,
    pub link: Option<Arc<str>>,
    pub extra: Option<Box<CharProps>>,
    pub ins: Option<RevMark>,
    pub del: Option<RevMark>,
    pub fmt_change: Option<Box<FmtChange<Fmt>>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FmtChange<T> {
    pub old: T,
    pub mark: RevMark,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct RevMark {
    pub id: Option<u32>,
    pub author: String,
    pub date: String,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Inline {
    Text(String, Fmt),
    Anchor(String),
    AnchorEnd(String),
    Image(Img),
    Chart(Chart),
    Figure(String),
    Control {
        control: Box<ContentControl>,
        text: String,
        fmt: Fmt,
    },
    Equation {
        linear: String,
        display: bool,
    },
    Ruby {
        base: String,
        ruby: String,
        fmt: Fmt,
    },
    Field {
        instr: String,
        result: String,
        fmt: Fmt,
        locked: bool,
    },
    FieldStart(String),
    FieldEnd,
    Note {
        endnote: bool,
        custom: String,
        blocks: Vec<FBlock>,
        fmt: Fmt,
    },
    Comment {
        id: u32,
        comment: Box<FComment>,
    },
    CommentEnd(u32),
    Shape {
        kind: ShapeKind,
        w: f32,
        h: f32,
        float: Option<Box<Float>>,
        blocks: Vec<FBlock>,
        look: BoxLook,
        path: Option<Arc<Freeform>>,
        link: Option<String>,
    },
    Group {
        w: f32,
        h: f32,
        float: Option<Box<Float>>,
        members: Vec<Member>,
        link: Option<String>,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FComment {
    pub parent: Option<u32>,
    pub author: String,
    pub initials: String,
    pub date: String,
    pub resolved: bool,
    pub blocks: Vec<FBlock>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Img {
    pub data: Arc<Vec<u8>>,
    pub ext: String,
    pub alt: String,
    pub w: f32,
    pub h: f32,
    pub crop: [f32; 4],
    pub float: Option<Box<Float>>,
    pub object: Option<Arc<OdfObject>>,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub spec: Arc<ChartSpec>,
    pub source: Option<Arc<OdfObject>>,
    pub alt: String,
    pub w: f32,
    pub h: f32,
    pub float: Option<Box<Float>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OdfObject {
    pub files: Vec<(String, Arc<Vec<u8>>)>,
    pub replacement: Option<Arc<Vec<u8>>>,
    pub mime: String,
    pub ole: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub inline: Inline,
    pub link: Option<String>,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoxLook {
    pub geometry: Option<Arc<String>>,
    pub fill: Option<Fill>,
    pub line: Option<(Rgb, f32)>,
    pub dash: LineDash,
    pub arrows: (bool, bool),
    pub inset: Option<[f32; 4]>,
    pub auto_fit: bool,
    pub vert: TextVert,
    pub conn: Option<Box<Conn>>,
    pub chain: Option<Box<Chain>>,
}

impl Default for BoxLook {
    fn default() -> Self {
        Self {
            geometry: None,
            fill: Some(Fill::solid(Rgb::WHITE)),
            line: Some((Rgb::BLACK, 0.75)),
            dash: LineDash::default(),
            arrows: (false, false),
            inset: None,
            auto_fit: false,
            vert: TextVert::default(),
            conn: None,
            chain: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chain {
    /// Store the two frame names contiguously. A boundary is always a UTF-8
    /// character boundary because it is captured before appending the target.
    names: String,
    boundary: Option<usize>,
}

impl Chain {
    pub fn new(mut name: String, next: Option<String>) -> Self {
        let boundary = next.map(|target| {
            let pos = name.len();
            name.push_str(&target);
            pos
        });
        Self { names: name, boundary }
    }
    pub fn name(&self) -> &str {
        self.boundary.map_or(&self.names, |i| &self.names[..i])
    }
    pub fn next(&self) -> Option<&str> {
        self.boundary.map(|i| &self.names[i..])
    }
    pub fn links(&self) -> (&str, Option<&str>) {
        let name = self.name();
        (name, self.next().filter(|to| !to.is_empty() && *to != name))
    }
}

#[test]
fn frame_names_preserve_source_and_remove_loops() {
    let link = Chain::new("α".into(), Some("β".into()));
    assert_eq!(link.links(), ("α", Some("β")));
    let same = Chain::new("α".into(), Some("α".into()));
    assert_eq!(same.next(), Some("α"));
    assert_eq!(same.links(), ("α", None));
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Conn {
    pub id: u32,
    pub start: Option<ConnEnd>,
    pub end: Option<ConnEnd>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FTable {
    pub rows: Vec<Vec<Cell>>,
    pub widths: Vec<f32>,
    pub borderless: bool,
    pub extra: Option<Box<TableExtra>>,
    pub kept: Option<Arc<str>>,
    pub wrap: Option<Box<(Vec<Arc<str>>, u32)>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TableExtra {
    pub width: Option<f32>,
    pub width_pct: Option<f32>,
    pub align: Option<Align>,
    pub fixed: bool,
    pub rtl: bool,
    pub space: [Option<f32>; 2],
    pub heights: Vec<Option<(f32, bool)>>,
    pub keep_rows: Vec<bool>,
    pub header_rows: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub blocks: Vec<FBlock>,
    pub width: Option<f32>,
    pub colspan: u32,
    pub rowspan: u32,
    pub covered: bool,
    pub vmerge_restart: bool,
    pub synthetic_covered: bool,
    pub header: bool,
    pub shading: Option<Rgb>,
    pub borders: Option<Borders>,
    pub valign: Option<VAlign>,
    pub margins: Option<[f32; 4]>,
    pub direction: TextDirection,
    pub picture: Option<Box<CellPic>>,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            blocks: Vec::new(),
            width: None,
            colspan: 1,
            rowspan: 1,
            covered: false,
            vmerge_restart: false,
            synthetic_covered: false,
            header: false,
            shading: None,
            borders: None,
            valign: None,
            margins: None,
            direction: TextDirection::default(),
            picture: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CellPic {
    pub img: Img,
    pub repeat: PictureRepeat,
    pub align: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListInfo {
    pub list: u32,
    pub num: u32,
    pub ordered: bool,
    pub level: u8,
    pub start: u32,
    pub label: Option<Label>,
}

impl Default for ListInfo {
    fn default() -> Self {
        Self { list: 0, num: 0, ordered: false, level: 0, start: 1, label: None }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Affix {
    storage: [u8; Self::MAX],
    bytes: u8,
}

impl Affix {
    pub const MAX: usize = 8;
    pub fn new(value: &str) -> Self {
        let mut result = Self::default();
        for c in value.chars() {
            if c.is_control() || c == '%' {
                continue;
            }
            let start = usize::from(result.bytes);
            let end = start + c.len_utf8();
            let Some(place) = result.storage.get_mut(start..end) else { break };
            c.encode_utf8(place);
            result.bytes = end as u8;
        }
        result
    }
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.storage[..usize::from(self.bytes)]).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Label {
    pub prefix: Affix,
    pub suffix: Affix,
    pub format: NumFormat,
    pub shown: u8,
    pub indent: Option<i16>,
    pub hanging: Option<i16>,
    pub align: Option<Align>,
}

impl Label {
    fn empty(format: NumFormat) -> Self {
        Self { format, prefix: Affix::default(), suffix: Affix::default(), shown: 1, indent: None, hanging: None, align: None }
    }
    pub fn bulleted(value: Option<char>) -> Self {
        let mut label = Self::empty(NumFormat::Bullet);
        if let Some(value) = value {
            label.prefix = Affix::new(value.encode_utf8(&mut [0; 4]));
        }
        label
    }
    pub fn twips(points: f32) -> Option<i16> {
        points.is_finite().then(|| (points.clamp(-1584., 1584.) * 20.).round() as i16)
    }
    pub fn placed(self, indent: f32, hanging: f32, align: Align) -> Self {
        Self { indent: Self::twips(indent), hanging: Self::twips(hanging), align: Some(align), ..self }
    }
    pub fn position(&self) -> Option<(f32, f32)> {
        self.indent.map(|left| (f32::from(left) / 20.0, f32::from(self.hanging.unwrap_or_default()) / 20.0))
    }
    pub fn bullet(&self) -> Option<char> {
        if self.format != NumFormat::Bullet {
            return None;
        }
        self.prefix.as_str().chars().next()
    }
    pub fn text(&self, level: u8) -> String {
        if self.format == NumFormat::Bullet {
            return self.bullet().unwrap_or('•').to_string();
        }
        let last = level.min(8) + 1;
        let mut text = self.prefix.as_str().to_owned();
        for slot in last + 1 - self.shown.clamp(1, last)..=last {
            text.push('%');
            text.push(char::from(b'0' + slot));
            if slot != last {
                text.push('.');
            }
        }
        text.push_str(self.suffix.as_str());
        text
    }
    pub fn of_level(format: NumFormat, text: &str) -> Self {
        if format == NumFormat::Bullet {
            return Self::bulleted(text.chars().next());
        }
        let mut result = Self::empty(format);
        let mut sections = text.split('%');
        result.prefix = Affix::new(sections.next().unwrap_or_default());
        let mut count = 0;
        for rest in sections {
            let mut chars = rest.chars();
            chars.next();
            result.suffix = Affix::new(chars.as_str());
            count += 1;
        }
        result.shown = count.clamp(1, 9);
        result
    }
}

pub fn shows_nothing(instruction: &str) -> bool {
    instruction.split_whitespace().next().is_some_and(|name| name.eq_ignore_ascii_case("ASK") || name.eq_ignore_ascii_case("SET"))
}

pub fn ruby_object(base: String, ruby: String, size: f32) -> InlineObject {
    let base_size = if size.is_finite() { size.clamp(1., 1584.) } else { RUBY_BASE_SIZE };
    let size = (base_size.floor() / 2.).max(1.);
    InlineObject::Ruby {
        base,
        ruby,
        base_size,
        size,
        raise: ruby_raise(0., base_size, size).clamp(0., 1584.),
        align: Default::default(),
        props: Default::default(),
        lang: String::new(),
    }
}

impl Inline {
    fn text(&self) -> Option<&str> {
        match self {
            Self::Text(value, _)
            | Self::Ruby { base: value, .. }
            | Self::Field { result: value, .. }
            | Self::Equation { linear: value, .. }
            | Self::Control { text: value, .. } => Some(value),
            _ => None,
        }
    }
}

impl Para {
    pub fn new(kind: Kind) -> Self {
        Self::from_runs(kind, Vec::new())
    }

    fn from_runs(kind: Kind, inlines: Vec<Inline>) -> Self {
        Self { kind, inlines, ..Self::default() }
    }

    /// Transfer the first run into an imported paragraph without copying its
    /// format or reserving extra inline slots for single-run paragraphs.
    pub fn from_text(kind: Kind, value: impl Into<String>, format: Fmt) -> Self {
        let content = value.into();
        if content.is_empty() {
            return Self::new(kind);
        }
        Self::from_runs(kind, vec![Inline::Text(content, format)])
    }
    pub fn textless(&self) -> bool {
        self.inlines.iter().all(|item| item.text().is_none() && !matches!(item, Inline::Note { .. } | Inline::Comment { .. }))
    }
    pub fn is_empty(&self) -> bool {
        self.inlines.iter().all(|item| matches!(item, Inline::Text(value, _) if value.is_empty()))
    }
    pub fn push_text(&mut self, value: &str, format: &Fmt) {
        crate::paragraphs::add_span(&mut self.inlines, value, format);
    }
    pub fn text(&self) -> String {
        self.inlines.iter().filter_map(Inline::text).collect()
    }
    pub fn shown_text(&self) -> String {
        let mut text = String::new();
        for item in &self.inlines {
            if let Inline::Field { instr, .. } = item
                && shows_nothing(instr)
            {
                continue;
            }
            match item {
                Inline::Text(value, fmt) => match fmt.font.as_deref() {
                    Some(font) if skaf_docs_reader_model::symbol_fonts::is_symbol_font(font) => {
                        text.push_str(&skaf_docs_reader_model::symbol_fonts::map_text(font, value))
                    }
                    _ => text.push_str(value),
                },
                _ => text.extend(item.text()),
            }
        }
        text
    }
    pub fn trim(&mut self) {
        let whitespace = [' ', '\n', '\t', '\r'];
        self.trim_with(&whitespace, &whitespace);
    }
    pub fn trim_with(&mut self, start: &[char], end: &[char]) {
        let first = self.inlines.iter().position(|item| !matches!(item, Inline::Text(text, _) if text.trim_start_matches(start).is_empty()));
        if let Some(first) = first {
            self.inlines.drain(..first);
        } else {
            self.inlines.clear();
            return;
        }
        if let Some(Inline::Text(text, _)) = self.inlines.first_mut() {
            let prefix = text.len() - text.trim_start_matches(start).len();
            text.drain(..prefix);
        }
        let remain = self.inlines.iter().rposition(|item| !matches!(item, Inline::Text(text, _) if text.trim_end_matches(end).is_empty()));
        self.inlines.truncate(remain.map_or(0, |index| index + 1));
        if let Some(Inline::Text(text, _)) = self.inlines.last_mut() {
            text.truncate(text.trim_end_matches(end).len());
        }
    }
}

fn grid_span(cell: &Cell) -> usize {
    cell.colspan.clamp(1, 63) as usize
}
impl FTable {
    pub fn cols(&self) -> usize {
        self.rows.iter().map(|row| row.iter().map(grid_span).sum()).max().unwrap_or_default()
    }
    pub fn widths_from_cells(&mut self) {
        let mut widths = vec![None; self.cols()];
        for row in &self.rows {
            let mut index = 0;
            for cell in row {
                if let Some(width) = cell.width {
                    widths[index].get_or_insert(width);
                }
                index += grid_span(cell);
            }
        }
        self.widths = widths.into_iter().collect::<Option<_>>().unwrap_or_default();
    }
    pub fn insert_covered(&mut self) {
        // Limit both amplification and work when a document uses oversized row spans.
        let mut remaining = 1 << 17;
        for index in 0..self.rows.len() {
            let (before, rest) = self.rows.split_at_mut(index + 1);
            let Some(row) = before.last() else { break };
            let mut column = 0;
            for cell in row {
                let span = grid_span(cell);
                for below in rest.iter_mut().take(cell.rowspan.clamp(1, 1000) as usize - 1) {
                    if remaining == 0 {
                        return;
                    }
                    remaining -= 1;
                    let mut found = 0;
                    let insert_at = below
                        .iter()
                        .position(|item| {
                            if found >= column {
                                return true;
                            }
                            found += grid_span(item);
                            false
                        })
                        .unwrap_or(below.len());
                    let explicit =
                        found == column && below.get(insert_at).is_some_and(|item| item.covered && (cell.vmerge_restart || item.synthetic_covered));
                    if !explicit && below.len() < 64 {
                        below.insert(insert_at, Cell { colspan: span as u32, covered: true, synthetic_covered: true, ..Cell::default() });
                    }
                }
                column += span;
            }
        }
    }
}

impl Cell {
    pub fn text(&self) -> String {
        fn copy(cell: &Cell, output: &mut String, depth: usize) {
            if depth > MAX_DEPTH {
                return;
            }
            for (index, block) in cell.blocks.iter().enumerate() {
                if index != 0 {
                    output.push('\n');
                }
                match block {
                    FBlock::Paragraph(para) => output.extend(para.inlines.iter().filter_map(Inline::text)),
                    FBlock::Grid(table) => {
                        for (index, inner) in table.rows.iter().flatten().enumerate() {
                            if index != 0 {
                                output.push(' ');
                            }
                            copy(inner, output, depth + 1);
                        }
                    }
                }
            }
        }
        let mut text = String::new();
        copy(self, &mut text, 0);
        text
    }
}
