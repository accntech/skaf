//! RTF's text-only compatibility model.
use crate::{esc_font, push_esc};
use skaf_docs_reader_model as source;
pub use source::props::VertAlign;
use std::{borrow::Cow, collections::HashMap, fmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
    Justified,
}

/// Owned values remain the editable interface. The text-only writer can
/// project a borrowed document without duplicating every run and font name.
pub type Document = TextDocument<String>;
pub type Table = Grid<String>;
pub type Cell = GridCell<String>;
pub type Para = Paragraph<String>;
pub type Run = Span<String>;
pub type CharFmt = Style<String>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextDocument<S> {
    pub blocks: Vec<Block<S>>,
    pub pictures_left_out: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block<S = String> {
    Para(Paragraph<S>),
    Table(Grid<S>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grid<S> {
    pub rows: Vec<Vec<GridCell<S>>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GridCell<S> {
    pub right: i32,
    pub paras: Vec<Paragraph<S>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Paragraph<S> {
    pub runs: Vec<Span<S>>,
    pub outline_level: Option<u8>,
    pub left_indent: i32,
    pub right_indent: i32,
    pub first_line_indent: i32,
    pub space_before: i32,
    pub space_after: i32,
    pub align: Option<Align>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Span<S> {
    pub text: S,
    pub fmt: Style<S>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Style<S> {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub vert_align: VertAlign,
    pub half_points: Option<u32>,
    pub color: Option<[u8; 3]>,
    pub font: Option<S>,
}

impl<S: AsRef<str>> Paragraph<S> {
    pub fn text(&self) -> String {
        let mut output = String::with_capacity(self.runs.iter().map(|run| run.text.as_ref().len()).sum());
        output.extend(self.runs.iter().map(|run| run.text.as_ref()));
        output
    }
}

impl<S> TextDocument<S> {
    pub fn paras(&self) -> impl Iterator<Item = &Paragraph<S>> {
        self.blocks.iter().flat_map(|block| {
            let (first, remaining) = match block {
                Block::Table(grid) => (None, &grid.rows[..]),
                Block::Para(text) => (Some(text), &[][..]),
            };
            first.into_iter().chain(remaining.iter().flatten().flat_map(|cell| cell.paras.iter()))
        })
    }
}

trait Storage<'a>: From<Cow<'a, str>> + PartialEq {
    fn append(&mut self, tail: &str);
}

impl Storage<'_> for String {
    fn append(&mut self, tail: &str) {
        self.push_str(tail);
    }
}

impl<'a> Storage<'a> for Cow<'a, str> {
    fn append(&mut self, tail: &str) {
        self.to_mut().push_str(tail);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotRtf;
impl fmt::Display for NotRtf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(r"Expected an RTF document beginning with {\rtf")
    }
}
impl std::error::Error for NotRtf {}

pub fn read(input: &[u8]) -> Result<Document, NotRtf> {
    let (parsed, lost) = crate::doc::decode(input, true).map_err(|_| NotRtf)?;
    Ok(project(&parsed, lost))
}

fn project<'a, S: Storage<'a>>(document: &'a source::Document, mut omitted: usize) -> TextDocument<S> {
    let mut blocks = Vec::with_capacity(document.body.len());
    for source in &document.body {
        let block = match source.as_ref() {
            source::Block::Text(text) => Block::Para(convert(text, &mut omitted)),
            source::Block::Grid(table) => {
                let mut rows = Vec::with_capacity(table.rows.len());
                for row in &table.rows {
                    let cells = row
                        .cells
                        .iter()
                        .map(|cell| {
                            let right = twips(cell.props.width);
                            GridCell { right, paras: cell_text(&cell.blocks, &mut omitted) }
                        })
                        .collect();
                    rows.push(cells);
                }
                Block::Table(Grid { rows })
            }
        };
        blocks.push(block);
    }
    TextDocument { blocks, pictures_left_out: omitted }
}

// A neutral cell flattens nested grids. Save cursors rather than recursing
// into externally supplied tables or copying a work list of every paragraph.
fn cell_text<'a, S: Storage<'a>>(blocks: &'a source::Blocks, omitted: &mut usize) -> Vec<Paragraph<S>> {
    let mut out = Vec::new();
    let mut todo = blocks.iter();
    let mut parents = Vec::new();
    loop {
        match todo.next().map(AsRef::as_ref) {
            Some(source::Block::Text(para)) => {
                out.push(convert(para, omitted));
                continue;
            }
            Some(source::Block::Grid(grid)) => parents.push((todo, grid.rows.iter().flat_map(|row| row.cells.iter()))),
            None => {}
        }
        let Some((siblings, cells)) = parents.last_mut() else { break };
        if let Some(cell) = cells.next() {
            todo = cell.blocks.iter();
        } else {
            todo = siblings.clone();
            parents.pop();
        }
    }
    out
}

fn twips(value: Option<f32>) -> i32 {
    value.map_or(0, |points| (points * 20.).round() as i32)
}

fn convert<'a, S: Storage<'a>>(para: &'a source::Paragraph, omitted: &mut usize) -> Paragraph<S> {
    use source::props::{TextColor, Underline};
    *omitted = omitted.saturating_add(para.objects.iter().filter(|obj| obj.is_drawing()).count());
    let mut objects = para.objects.iter();
    let mut runs: Vec<Span<S>> = Vec::new();
    for (range, style) in para.run_ranges() {
        let Some(raw) = para.text.get(range) else { continue };
        let mut pieces = raw.split(source::para::OBJ);
        let mut text = Cow::Borrowed(pieces.next().unwrap_or_default());
        for piece in pieces {
            if let Some(source::InlineObject::Field { result, .. }) = objects.next() {
                text.to_mut().push_str(result);
            }
            if !piece.is_empty() {
                text.to_mut().push_str(piece);
            }
        }
        if text.is_empty() {
            continue;
        }
        let vert_align = match style.position {
            None => style.vert_align.unwrap_or_default(),
            Some(n) if n > 0. => VertAlign::Superscript,
            Some(n) if n < 0. => VertAlign::Subscript,
            Some(_) => VertAlign::Baseline,
        };
        let fmt = Style {
            bold: style.bold == Some(true),
            strike: style.strike == Some(true),
            italic: style.italic == Some(true),
            underline: style.underline.is_some_and(|line| line != Underline::None),
            half_points: style.size.map(|size| (2. * size).round() as u32),
            font: style.font.as_deref().map(|name| S::from(Cow::Borrowed(name))),
            color: match style.color {
                Some(TextColor(Some(source::Rgb(r, g, b)))) => Some([r, g, b]),
                _ => None,
            },
            vert_align,
        };
        match runs.last_mut() {
            Some(run) if run.fmt == fmt => run.text.append(&text),
            _ => runs.push(Span { text: S::from(text), fmt }),
        }
    }
    let layout = &para.props;
    Paragraph {
        runs,
        outline_level: layout.outline_level.filter(|level| *level <= 8),
        align: layout.align.map(|value| match value {
            source::Align::Justify => Align::Justified,
            source::Align::Right => Align::Right,
            source::Align::Center => Align::Center,
            _ => Align::Left,
        }),
        left_indent: twips(layout.indent_left),
        first_line_indent: twips(layout.indent_first),
        right_indent: twips(layout.indent_right),
        space_before: twips(layout.space_before),
        space_after: twips(layout.space_after),
    }
}

/// Emit the compatibility subset directly from a reader document. Return the
/// number of pictures omitted by the text-only conversion.
pub fn write_text_only(document: &source::Document, default_font: &str) -> (String, usize) {
    let view = project::<Cow<'_, str>>(document, 0);
    (serialize(&view, default_font), view.pictures_left_out)
}

pub fn write(doc: &Document, default_font: &str) -> String {
    serialize(doc, default_font)
}

fn serialize<S: AsRef<str>>(doc: &TextDocument<S>, default_font: &str) -> String {
    use fmt::Write;
    let mut fonts = vec![default_font];
    let mut font_indices = HashMap::from([(default_font, 0usize)]);
    let mut colors = Vec::<[u8; 3]>::new();
    let mut color_indices = HashMap::new();
    for run in doc.paras().flat_map(|para| &para.runs) {
        if let Some(font) = run.fmt.font.as_ref().map(AsRef::as_ref).filter(|font| !font.eq_ignore_ascii_case(default_font))
            && fonts.len() < crate::MAX_FONTS
            && let std::collections::hash_map::Entry::Vacant(slot) = font_indices.entry(font)
        {
            slot.insert(fonts.len());
            fonts.push(font);
        }
        if let Some(color) = run.fmt.color
            && colors.len() + 1 < crate::MAX_COLORS
            && let std::collections::hash_map::Entry::Vacant(slot) = color_indices.entry(color)
        {
            colors.push(color);
            slot.insert(colors.len());
        }
    }
    let mut out = String::from(r"{\rtf1\ansi\ansicpg1252\deff0\uc1{\fonttbl");
    for (index, font) in fonts.iter().enumerate() {
        let _ = write!(out, r"{{\f{index}\fnil {};}}", esc_font(font));
    }
    out.push_str("}\n");
    if !colors.is_empty() {
        out.push_str(r"{\colortbl;");
        for [r, g, b] in colors {
            let _ = write!(out, r"\red{r}\green{g}\blue{b};");
        }
        out.push_str("}\n");
    }
    let para_out = |out: &mut String, para: &Paragraph<S>, cell: bool| {
        let _ = write!(out, r"\pard{}", if cell { r"\intbl" } else { "" });
        if let Some(align) = para.align {
            out.push_str(match align {
                Align::Left => r"\ql",
                Align::Center => r"\qc",
                Align::Right => r"\qr",
                Align::Justified => r"\qj",
            });
        }
        if let Some(level) = para.outline_level {
            let _ = write!(out, r"\outlinelevel{level}");
        }
        for (name, n) in
            [("li", para.left_indent), ("ri", para.right_indent), ("fi", para.first_line_indent), ("sb", para.space_before), ("sa", para.space_after)]
        {
            if n != 0 {
                let _ = write!(out, r"\{name}{n}");
            }
        }
        out.push(' ');
        for Span { text, fmt } in &para.runs {
            let font = fmt.font.as_ref().map(AsRef::as_ref).and_then(|f| font_indices.get(f)).filter(|&&index| index != 0);
            let color = fmt.color.and_then(|c| color_indices.get(&c));
            let start = out.len();
            for (flag, word) in [(fmt.bold, r"\b"), (fmt.italic, r"\i"), (fmt.underline, r"\ul"), (fmt.strike, r"\strike")] {
                if flag {
                    out.push_str(word);
                }
            }
            match fmt.vert_align {
                VertAlign::Superscript => out.push_str(r"\super"),
                VertAlign::Subscript => out.push_str(r"\sub"),
                _ => {}
            }
            if let Some(font) = font {
                let _ = write!(out, r"\f{font}");
            }
            if let Some(color) = color {
                let _ = write!(out, r"\cf{color}");
            }
            if let Some(size) = fmt.half_points {
                let _ = write!(out, r"\fs{size}");
            }
            if out.len() == start {
                push_esc(out, text.as_ref());
            } else {
                out.insert(start, '{');
                out.push(' ');
                push_esc(out, text.as_ref());
                out.push('}');
            }
        }
    };
    for block in &doc.blocks {
        match block {
            Block::Para(para) => {
                para_out(&mut out, para, false);
                out.push_str("\\par\n");
            }
            Block::Table(table) => {
                for row in table.rows.iter().filter(|row| !row.is_empty()) {
                    out.push_str(r"\trowd\trgaph108");
                    for cell in row {
                        let _ = write!(out, r"\cellx{}", cell.right);
                    }
                    for cell in row {
                        for (index, para) in cell.paras.iter().enumerate() {
                            if index > 0 {
                                out.push_str(r"\par");
                            }
                            para_out(&mut out, para, true);
                        }
                        if cell.paras.last().is_some_and(|para| para.runs.is_empty()) {
                            out.push_str(r"\par");
                        }
                        out.push_str(r"\cell");
                    }
                    out.push_str("\\row\n");
                }
                out.push_str(r"\pard");
            }
        }
    }
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borrowed_and_owned_text_exports_agree() {
        let doc = source::Document::from_text("Only text {one} \\ two\nA second line with λ");
        let borrowed = project::<Cow<'_, str>>(&doc, 0);
        let owned = project::<String>(&doc, 0);
        let first = &borrowed.paras().next().unwrap().runs[0];
        assert!(matches!(first.text, Cow::Borrowed(_)));
        let (rtf, lost) = write_text_only(&doc, "Arial");
        assert_eq!(lost, 0);
        assert_eq!(rtf, write(&owned, "Arial"));
        let back = read(rtf.as_bytes()).unwrap();
        assert_eq!(back.paras().map(Paragraph::text).collect::<Vec<_>>(), owned.paras().map(Paragraph::text).collect::<Vec<_>>());
    }
}
