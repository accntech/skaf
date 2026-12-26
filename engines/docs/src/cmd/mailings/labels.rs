use std::sync::Arc;

use skaf_docs_model::props::{Align, Borders, CharProps, HeightRule, VAlign};
use skaf_docs_model::{Block, Blocks, Document, Paragraph, Pos, Table, para_block};

use super::merge::Recipients;
use super::{CmdError, CmdResult, SectionProps, Selection, Session, Value, json, p};

/// US stock dimensions are expressed in inches. ISO stock uses millimeters,
/// rounded to one tenth of a point to match saved page setup values.
const fn stock_mm(mm: u32) -> f32 {
    ((mm * 7200 + 127) / 254) as f32 / 10.
}
pub const ENVELOPE_SIZES: [(&str, f32, f32); 8] = [
    ("Envelope #10", 9.5 * 72., 4.125 * 72.),
    ("Envelope #9", 8.875 * 72., 3.875 * 72.),
    ("Envelope Monarch", 7.5 * 72., 3.875 * 72.),
    ("Envelope DL", stock_mm(220), stock_mm(110)),
    ("Envelope C4", stock_mm(324), stock_mm(229)),
    ("Envelope C5", stock_mm(229), stock_mm(162)),
    ("Envelope C6", stock_mm(162), stock_mm(114)),
    ("Envelope B5", stock_mm(250), stock_mm(176)),
];

const MAX_LABEL_TEXT: usize = 2_000;
const MAX_ADDRESS_LINES: usize = 20;
const MAX_LABEL_CELLS: usize = 500_000;
const MAX_LABEL_BYTES: usize = super::MAX_TEXT_BYTES;

fn text_param<'a>(params: &'a Value, key: &str) -> Result<Option<&'a str>, CmdError> {
    let text = p::str(params, key);
    if text.is_some_and(|text| text.chars().nth(MAX_LABEL_TEXT).is_some()) {
        return Err(CmdError::Params(format!("Limit `{key}` to {MAX_LABEL_TEXT} characters.")));
    }
    Ok(text)
}

fn envelope_dimensions(params: &Value) -> Result<(f32, f32), CmdError> {
    if let Some((w, h)) = p::f32(params, "width").zip(p::f32(params, "height")) {
        return Ok((w.max(h).clamp(144.0, 1584.0), w.min(h).clamp(144.0, 1584.0)));
    }
    let size = p::str(params, "size").unwrap_or("#10").trim();
    ENVELOPE_SIZES
        .iter()
        .find_map(|&(name, w, h)| {
            [Some(name), name.strip_prefix("Envelope ")].into_iter().flatten().any(|alias| alias.eq_ignore_ascii_case(size)).then_some((w, h))
        })
        .ok_or_else(|| CmdError::Params(format!("unknown envelope size `{size}`")))
}

fn address_line(text: &str, indent: Option<f32>, props: &CharProps) -> Paragraph {
    let mut line = Paragraph::with_text(text, props.clone()).styled("NoSpacing");
    line.props.indent_left = indent;
    line
}

pub(super) fn envelopes(s: &mut Session, params: &Value) -> CmdResult {
    let (width, height) = envelope_dimensions(params)?;
    let returned = text_param(params, "return")?.unwrap_or_default();
    let delivery = text_param(params, "delivery")?;
    let generated;
    let delivery = match delivery {
        Some(text) => text,
        None if s.merge.rows.is_empty() => "Recipient\nDelivery address\nTown, region and postal code",
        None => {
            generated = Recipients::new(&s.merge).address(s.merge.record);
            &generated
        }
    };
    let style = SectionProps {
        page_w: width,
        page_h: height,
        landscape: true,
        margin_top: 22.0,
        margin_bottom: 22.0,
        margin_left: 22.0,
        margin_right: 22.0,
        ..Default::default()
    };
    let return_lines: Vec<_> = if returned.is_empty() { Vec::new() } else { returned.split('\n').take(MAX_ADDRESS_LINES).collect() };
    let spacer_count = (6usize.saturating_sub(return_lines.len())).max(1) + 2;
    let return_font = CharProps { size: Some(10.0), ..Default::default() };
    let mut paragraphs: Vec<_> = return_lines.into_iter().map(|line| address_line(line, None, &return_font)).collect();
    paragraphs.extend((0..spacer_count).map(|_| Paragraph::new().styled("NoSpacing")));
    paragraphs.extend(delivery.split('\n').take(MAX_ADDRESS_LINES).map(|line| address_line(line, Some(width * 0.42), &CharProps::default())));
    if p::bool(params, "add") == Some(true) {
        if let Some(last) = paragraphs.last_mut() {
            last.section = Some(Box::new(style));
        }
        let inserted = paragraphs.len();
        s.doc.body.splice(..0, paragraphs.into_iter().map(para_block));
        s.sel = Selection::caret(Pos::body(0, 0));
        return Ok(json!({"width": width, "height": height, "added": inserted}));
    }
    let mut document = Document::new();
    document.last_section = style;
    document.body = paragraphs.into_iter().map(para_block).collect();
    s.add_document(document);
    Ok(json!({"width": width, "height": height}))
}

/// Physical label sheet dimensions in points. Pitch measures the distance between label edges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabelProduct<Text = &'static str> {
    pub id: Text,
    pub kind: Text,
    pub paper: Text,
    pub horizontal: LabelAxis,
    pub vertical: LabelAxis,
}

/// Label geometry along one physical page axis, in typographic points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabelAxis {
    pub count: usize,
    pub size: f32,
    pub inset: f32,
    pub pitch: f32,
}

impl LabelAxis {
    const fn stock(count: usize, size: f32, inset: f32, pitch: f32, scale: f32) -> Self {
        Self { count, size: size * scale, inset: inset * scale, pitch: pitch * scale }
    }
}

const MM: f32 = 72.0 / 25.4;

const fn stock(id: &'static str, kind: &'static str, a4: bool, [cols, rows]: [usize; 2], dims: [f32; 6]) -> LabelProduct {
    let paper = if a4 { "A4" } else { "Letter" };
    let unit = if a4 { MM } else { 1.0 };
    let [width, height, top, side, across, down] = dims;
    LabelProduct {
        id,
        kind,
        paper,
        horizontal: LabelAxis::stock(cols, width, side, across, unit),
        vertical: LabelAxis::stock(rows, height, top, down, unit),
    }
}

pub const LABEL_PRODUCTS: [LabelProduct; 9] = [
    stock("letter-3x10", "address", false, [3, 10], [189.0, 72.0, 36.0, 13.5, 198.0, 72.0]),
    stock("letter-2x10", "address", false, [2, 10], [288.0, 72.0, 36.0, 11.25, 301.5, 72.0]),
    stock("letter-2x7", "address", false, [2, 7], [288.0, 96.0, 60.0, 11.25, 301.5, 96.0]),
    stock("letter-2x5", "shipping", false, [2, 5], [288.0, 144.0, 36.0, 11.25, 301.5, 144.0]),
    stock("letter-4x20", "return", false, [4, 20], [126.0, 36.0, 36.0, 21.6, 147.6, 36.0]),
    stock("a4-3x7", "address", true, [3, 7], [63.5, 38.1, 15.15, 7.21, 66.04, 38.1]),
    stock("a4-2x7", "address", true, [2, 7], [99.1, 38.1, 15.15, 4.65, 101.6, 38.1]),
    stock("a4-3x8", "address", true, [3, 8], [63.5, 33.9, 12.9, 7.21, 66.04, 33.9]),
    stock("a4-2x4", "shipping", true, [2, 4], [99.1, 67.7, 13.1, 4.65, 101.6, 67.7]),
];

impl LabelProduct {
    pub fn by_id(id: &str) -> Option<&'static Self> {
        let (sheet, _) = id.split_once('-')?;
        let stock = match sheet {
            "letter" => &LABEL_PRODUCTS[..5],
            "a4" => &LABEL_PRODUCTS[5..],
            _ => return None,
        };
        stock.iter().find(|product| product.id == id)
    }
}

impl<Text: AsRef<str>> LabelProduct<Text> {
    pub fn size_text(&self) -> String {
        let dimensions = [self.horizontal.size, self.vertical.size];
        match self.paper.as_ref() {
            "A4" => {
                let [w, h] = dimensions.map(|v| v / MM);
                format!("{w:.1} × {h:.1} mm")
            }
            _ => {
                let [w, h] = dimensions.map(|v| (v / 72. * 1000.).round() / 1000.);
                format!(r#"{w}" × {h}""#)
            }
        }
    }
}

/// Grid tracks alternate labels and spacer cells where the physical pitch requires a gap.
struct Axis {
    sizes: Vec<f32>,
    stride: usize,
}

impl Axis {
    fn new(count: usize, size: f32, pitch: f32) -> Self {
        let gap = pitch - size;
        if gap <= 0.5 {
            Self { sizes: vec![size; count], stride: 1 }
        } else {
            let sizes = (0..count * 2 - 1).map(|index| if index % 2 == 0 { size } else { gap }).collect();
            Self { sizes, stride: 2 }
        }
    }
}

fn label_lines(address: &str) -> Blocks {
    address
        .split('\n')
        .take(MAX_ADDRESS_LINES)
        .map(|line| {
            let mut paragraph = address_line(line, Some(9.0), &CharProps::default());
            paragraph.props.align = Some(Align::Left);
            para_block(paragraph)
        })
        .collect()
}

/// A sheet has two grids. Address numbers count printable positions only,
/// while table indices include any gutters required by the stock.
struct Sheet {
    across: Axis,
    down: Axis,
    capacity: usize,
    section: SectionProps,
}

impl Sheet {
    fn for_stock(product: &LabelProduct, rows: usize, columns: usize) -> Self {
        let x = product.horizontal;
        let y = product.vertical;
        let (page_w, page_h) = match product.paper {
            "A4" => (595.3, 841.9),
            _ => (612., 792.),
        };
        let remaining = page_w - x.inset - x.pitch * (columns - 1) as f32;
        Self {
            across: Axis::new(columns, x.size, x.pitch),
            down: Axis::new(rows, y.size, y.pitch),
            capacity: columns * rows,
            section: SectionProps {
                page_w,
                page_h,
                header: 0.,
                footer: 0.,
                margin_left: x.inset,
                margin_top: y.inset,
                margin_right: (remaining - x.size).max(0.),
                margin_bottom: 0.,
                ..Default::default()
            },
        }
    }

    fn pages(&self, records: usize) -> Result<usize, CmdError> {
        let count = records.div_ceil(self.capacity).max(1);
        if count > MAX_LABEL_CELLS / self.across.sizes.len() / self.down.sizes.len() {
            return Err(CmdError::Failed("Choose fewer recipients or a smaller printable grid.".into()));
        }
        Ok(count)
    }

    /// Fill the final cell directly so no page template or placeholder
    /// paragraph is allocated for each populated address.
    fn table(&self, mut content: impl FnMut() -> Result<Blocks, CmdError>) -> Result<Table, CmdError> {
        use skaf_docs_model::table::{Cell, Row};
        let mut table = Table { grid: self.across.sizes.clone(), rows: Vec::with_capacity(self.down.sizes.len()), ..Default::default() };
        table.props.fixed = true;
        table.props.style = None;
        table.props.borders = Some(Borders::default());
        for (r, &height) in self.down.sizes.iter().enumerate() {
            let mut row = Row { cells: Vec::with_capacity(table.grid.len()), ..Default::default() };
            row.props.height_rule = HeightRule::Exact;
            row.props.height = Some(height);
            for (c, &width) in table.grid.iter().enumerate() {
                let mut cell = if r.is_multiple_of(self.down.stride) && c.is_multiple_of(self.across.stride) {
                    let mut label = Cell { blocks: content()?, ..Default::default() };
                    label.props.valign = Some(VAlign::Center);
                    label.props.span = 1;
                    label
                } else {
                    Cell::empty()
                };
                cell.props.width = Some(width);
                row.cells.push(cell);
            }
            table.rows.push(row);
        }
        Ok(table)
    }
}

pub(super) fn labels(s: &mut Session, params: &Value) -> CmdResult {
    let id = p::str(params, "product").unwrap_or(LABEL_PRODUCTS[0].id);
    let stock = LabelProduct::by_id(id).ok_or_else(|| CmdError::Params(format!("The label product {id:?} was not found.")))?;
    let count = |key, axis: LabelAxis, limit| p::u64(params, key).map_or(axis.count, |n| n.clamp(1, limit) as usize);
    let cols = count("cols", stock.horizontal, 10);
    let rows = count("rows", stock.vertical, 40);
    let target = params.get("single").filter(|v| !v.is_null()).map(|v| {
        let position = |k: &str, length: usize| v[k].as_u64().unwrap_or(1).clamp(1, length as u64) as usize - 1;
        position("row", rows) * cols + position("col", cols)
    });
    let text = text_param(params, "text")?;
    let list = target.is_none() && p::bool(params, "fromRecipients").unwrap_or(text.is_none() && !s.merge.rows.is_empty());
    let sheet = Sheet::for_stock(stock, rows, cols);
    let records = if list { s.merge.rows.len() } else { 0 };
    let pages = sheet.pages(records)?;
    let addresses = list.then(|| Recipients::new(&s.merge));
    let text = text.unwrap_or("Contact name\nMailing address\nCity, region and postal code");
    let repeat = (!list).then(|| label_lines(text));
    let empty = label_lines("");
    let mut remaining = MAX_LABEL_BYTES;
    let mut filled = 0usize;
    let mut index = 0usize;
    let mut next = || {
        let slot = index;
        index += 1;
        if let Some(copy) = &repeat {
            if target.is_none_or(|wanted| wanted == slot) {
                filled += usize::from(!text.is_empty());
                return Ok(copy.clone());
            }
        } else if let Some(book) = &addresses
            && slot < records
        {
            let value = book.address(slot);
            remaining =
                remaining.checked_sub(value.len()).ok_or_else(|| CmdError::Failed("Reduce the address text to fit the output text limit.".into()))?;
            filled += usize::from(!value.is_empty());
            return Ok(label_lines(&value));
        }
        Ok(empty.clone())
    };
    let mut body = Vec::with_capacity(2 * pages);
    for page in 1..=pages {
        body.push(Arc::new(Block::Grid(sheet.table(&mut next)?)));
        let mut end = Paragraph::new();
        end.section = (page < pages).then(|| Box::new(sheet.section.clone()));
        body.push(para_block(end));
    }
    let mut document = Document::new();
    document.body = body;
    document.last_section = sheet.section;
    s.add_document(document);
    let labels = if target.is_some() { 1 } else { index };
    Ok(json!({"product": id, "labels":labels,"filled":filled}))
}

#[cfg(test)]
mod limits {
    use super::*;
    #[test]
    fn gutters_are_billed_before_allocating_a_sheet() {
        let sheet = Sheet::for_stock(&LABEL_PRODUCTS[0], 10, 3);
        let pages = MAX_LABEL_CELLS / 50;
        assert_eq!(sheet.pages(0).unwrap(), 1);
        assert_eq!(sheet.pages(pages * 30).unwrap(), pages);
        assert!(sheet.pages(pages * 30 + 1).is_err());
        assert!(sheet.pages(usize::MAX).is_err());
    }
}
