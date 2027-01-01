//! Read rectangular tables without building a second set of model records.
//! Return None for a layout the direct reader cannot represent precisely.
use super::{El, controls, formatting, review::Review, toggle};
use document::{
    Block, Cell, RevisionKind, Row, Table,
    para::{Anchor, FloatAlign},
    para_block,
    props::{
        Borders, CellDiagonalBorders, HeightRule, PropChange, Shading, ShadingPattern, TableFloat, TableIndent, TableIndentKind, TableLook,
        TableProps, TextDirection, VMerge,
    },
    table::{MAX_COLS, MAX_ROWS},
};
use std::sync::Arc;

fn measure(node: &El) -> Option<f32> {
    let value = node.attr_u32("w:w")?;
    (120..=31680).contains(&value).then_some(value as f32 / 20.)
}
fn simple(node: &El) -> bool {
    node.attrs.is_empty()
}
fn leaf(node: &El) -> bool {
    node.elements().next().is_none()
}

fn properties(node: &El, p: &mut TableProps, mut review: Option<&mut Review>) -> Option<()> {
    if !simple(node) {
        return None;
    }
    let mut overlap = None;
    for item in node.elements() {
        match item.name.as_str() {
            "w:tblpPr" if p.float.is_none() => p.float = Some(placement(item)?),
            "w:tblOverlap" if overlap.is_none() => {
                overlap = Some(match formatting::value(item)? {
                    "overlap" => true,
                    "never" => false,
                    _ => return None,
                });
            }
            "w:tblCellMar" => p.cell_margins = Some(full_margins(item)?),
            "w:tblBorders" => p.borders = Some(formatting::borders(item)?),
            "w:tblPrChange" | "w:tblPrExChange" if p.fmt_change.is_none() => {
                let valid = matches!((item.name.as_str(), node.name.as_str()), ("w:tblPrChange", "w:tblPr") | ("w:tblPrExChange", "w:tblPrEx"));
                if !valid {
                    return None;
                }
                let changes = review.as_deref_mut()?;
                let previous = super::review::single_snapshot(item, &node.name)?;
                let mut old = TableProps::default();
                properties(previous, &mut old, None)?;
                p.fmt_change = PropChange::boxed(changes.revision(item, RevisionKind::Format)?, old);
            }
            _ if !leaf(item) => return None,
            "w:tblStyle" => p.style = Some(formatting::value(item)?.to_owned()),
            "w:bidiVisual" => p.bidi_visual = formatting::flag(item)?,
            "w:jc" => p.align = Some(formatting::align(formatting::value(item)?)?),
            "w:tblCellSpacing" => {
                let spacing = dxa(item).filter(|value| *value >= 0.)?;
                p.cell_spacing = (spacing != 0. || node.is("w:tblPrEx")).then_some(spacing);
            }
            "w:tblInd" => {
                (p.indent, p.indent_detail) = indentation(item)?;
            }
            "w:tblCaption" => p.caption = Some(formatting::value(item)?.to_owned()),
            "w:tblDescription" => p.description = Some(formatting::value(item)?.to_owned()),
            "w:shd" if item.attr("w:val") == Some("nil") => (),
            "w:shd" => p.shading = Some(formatting::shading(item)?),
            "w:tblW" if item.attrs.len() == 2 => match item.attr("w:type")? {
                "dxa" => p.width = Some(dxa(item)?),
                "pct" => p.width_pct = Some(percent(item)?),
                "auto" if item.attr("w:w") == Some("0") => (),
                _ => return None,
            },
            "w:tblLayout" if item.attrs.len() == 1 && item.attr("w:type") == Some("fixed") => p.fixed = true,
            "w:tblLayout" if item.attrs.len() == 1 && item.attr("w:type") == Some("autofit") => {
                p.fixed = false;
                p.explicit_autofit = node.is("w:tblPrEx");
            }
            "w:tblLook" => p.look = table_look(item)?,
            _ => return None,
        }
    }
    if let Some(overlap) = overlap {
        p.float.as_mut()?.overlap = overlap;
    }
    Some(())
}

fn table_look(node: &El) -> Option<TableLook> {
    formatting::leaf(node, &["w:val", "w:firstRow", "w:lastRow", "w:firstColumn", "w:lastColumn", "w:noHBand", "w:noVBand"])?;
    let mask = formatting::optional(node.attr("w:val"), |s| u16::from_str_radix(s, 16).ok())?;
    let mut style = mask.map(TableLook::from_word_mask).unwrap_or_default();
    for (condition, attribute, inverted) in document::props::TableLookOption::WORD_ATTRIBUTES {
        if let Some(value) = node.attr(attribute) {
            style.set(condition, toggle(Some(value))? ^ inverted);
        }
    }
    Some(style)
}

fn placement(node: &El) -> Option<TableFloat> {
    formatting::leaf(
        node,
        &[
            "w:leftFromText",
            "w:topFromText",
            "w:rightFromText",
            "w:bottomFromText",
            "w:horzAnchor",
            "w:vertAnchor",
            "w:tblpX",
            "w:tblpY",
            "w:tblpXSpec",
            "w:tblpYSpec",
        ],
    )?;
    let anchor = |key, text| {
        Some(match node.attr(key) {
            None => Anchor::Column,
            Some("text") => text,
            Some("margin") => Anchor::Margin,
            Some("page") => Anchor::Page,
            _ => return None,
        })
    };
    let align = |key, start, end| {
        formatting::optional(node.attr(key), |s| {
            Some(match s {
                "center" => FloatAlign::Center,
                "inside" => FloatAlign::Inside,
                "outside" => FloatAlign::Outside,
                s if s == start => FloatAlign::Start,
                s if s == end => FloatAlign::End,
                _ => return None,
            })
        })
    };
    let offset = |key| node.attr(key).map_or(Some(0.), formatting::twips);
    let distance = |key| offset(key).filter(|&v| v >= 0.);
    Some(TableFloat {
        h_rel: anchor("w:horzAnchor", Anchor::Column)?,
        v_rel: anchor("w:vertAnchor", Anchor::Paragraph)?,
        x: offset("w:tblpX")?,
        y: offset("w:tblpY")?,
        h_align: align("w:tblpXSpec", "left", "right")?,
        v_align: align("w:tblpYSpec", "top", "bottom")?,
        dist: [distance("w:leftFromText")?, distance("w:topFromText")?, distance("w:rightFromText")?, distance("w:bottomFromText")?],
        overlap: true,
    })
}

fn cell(
    node: &El,
    remaining: &mut usize,
    depth: usize,
    review: &mut Review,
    paragraph: &mut impl FnMut(&El, &mut Review) -> Option<document::Paragraph>,
) -> Option<Cell> {
    if !simple(node) || node.name != "w:tc" {
        return None;
    }
    let mut cell = Cell::empty();
    cell.blocks.clear();
    let mut boundaries = Vec::new();
    for (idx, item) in node.elements().enumerate() {
        match item.name.as_str() {
            "w:p" | "w:tbl" | "w:sdt" => {
                let start = cell.blocks.len();
                cell_block(item, &mut cell.blocks, remaining, depth, 0, review, paragraph)?;
                if let Some(block) = cell.blocks.get_mut(start) {
                    super::chunks::insert_boundary(block, &mut boundaries);
                }
            }
            name if is_range_marker(name) => read_range(item, remaining, review, paragraph, &mut boundaries)?,
            "w:tcPr" if idx == 0 && simple(item) => {
                cell_properties(item, &mut cell.props, Some(review))?;
            }
            _ => return None,
        }
    }
    close_ranges(&mut cell.blocks, boundaries)?;
    (!cell.blocks.is_empty()).then_some(cell)
}
/// Ordinary cell edges and corner-to-corner rules share one wire record.
pub(super) fn cell_borders(item: &El) -> Option<(Option<Borders>, Option<Box<CellDiagonalBorders>>)> {
    if !item.attrs.is_empty() {
        return None;
    }
    let mut edges = Borders::default();
    let mut diagonals = CellDiagonalBorders::default();
    for rule in item.elements() {
        let border = match rule.name.as_str() {
            "w:top" => &mut edges.outer[0],
            "w:left" | "w:start" => &mut edges.outer[3],
            "w:bottom" => &mut edges.outer[2],
            "w:right" | "w:end" => &mut edges.outer[1],
            "w:insideH" | "w:between" => &mut edges.seams[0],
            "w:insideV" => &mut edges.seams[1],
            "w:tl2br" => &mut diagonals.top_left_to_bottom_right,
            "w:tr2bl" => &mut diagonals.top_right_to_bottom_left,
            _ => return None,
        };
        if border.is_some() {
            return None;
        }
        *border = Some(formatting::border(rule)?);
    }
    let has_diagonals = diagonals != CellDiagonalBorders::default();
    // Retain an explicit empty record, but do not invent an empty perimeter
    // for a source that specifies only its diagonals.
    let perimeter = (!has_diagonals || edges != Borders::default()).then_some(edges);
    Some((perimeter, has_diagonals.then(|| Box::new(diagonals))))
}

pub(super) fn conditional_regions(node: &El) -> Option<u16> {
    const KEYS: [&str; 12] = [
        "w:firstRow",
        "w:lastRow",
        "w:firstColumn",
        "w:lastColumn",
        "w:oddVBand",
        "w:evenVBand",
        "w:oddHBand",
        "w:evenHBand",
        "w:firstRowFirstColumn",
        "w:firstRowLastColumn",
        "w:lastRowFirstColumn",
        "w:lastRowLastColumn",
    ];
    if node.elements().next().is_some() {
        return None;
    }
    let mut value = None;
    let mut explicit = 0;
    let mut bits = 0;
    for (name, flag) in &node.attrs {
        if name == "w:val" {
            if value.is_some() || flag.len() != 12 || !flag.bytes().all(|bit| matches!(bit, b'0' | b'1')) {
                return None;
            }
            value = Some(u16::from_str_radix(flag, 2).ok()?);
        } else {
            let index = KEYS.iter().position(|key| *key == name)?;
            let bit = 1u16 << (11 - index);
            if explicit & bit != 0 {
                return None;
            }
            explicit |= bit;
            if toggle(Some(flag))? {
                bits |= bit;
            }
        }
    }
    Some((value.unwrap_or(0) & !explicit) | bits)
}

pub(super) fn shading_record(node: &El) -> Option<Shading> {
    use document::Rgb;
    formatting::leaf(node, &["w:val", "w:color", "w:fill", "w:themeFill", "w:themeFillTint", "w:themeFillShade"])?;
    let color = |attr| match node.attr(attr) {
        None | Some("auto") => Some(None),
        Some(value) if value.len() == 6 => Some(Some(Rgb::parse(value)?)),
        _ => None,
    };
    Some(Shading {
        pattern: ShadingPattern::from_ooxml(node.attr("w:val").unwrap_or("clear"))?,
        foreground: color("w:color")?,
        background: color("w:fill")?,
    })
}

pub(super) fn explicit_shading(record: Shading) -> Option<Shading> {
    (record.pattern != ShadingPattern::Clear || record.foreground.is_some() || record.background.is_none()).then_some(record)
}

fn cell_properties(item: &El, props: &mut document::props::CellProps, mut review: Option<&mut Review>) -> Option<()> {
    if !item.attrs.is_empty() {
        return None;
    }
    for prop in item.elements() {
        match prop.name.as_str() {
            "w:cnfStyle" if props.table_regions.is_none() => props.table_regions = Some(conditional_regions(prop)?),
            "w:tcBorders" if props.borders.is_none() && props.diagonal_borders.is_none() => {
                (props.borders, props.diagonal_borders) = cell_borders(prop)?;
            }
            "w:tcMar" => {
                let values = margins(prop)?;
                if let [Some(t), Some(l), Some(b), Some(r)] = values {
                    props.margins = Some([t, l, b, r]);
                } else {
                    props.partial_margins = Some(values);
                }
            }
            "w:tcPrChange" if props.fmt_change.is_none() => {
                let old = super::review::single_snapshot(prop, "w:tcPr")?;
                let revision = review.as_deref_mut()?.revision(prop, document::RevisionKind::Format)?;
                let mut before = document::props::CellProps::default();
                cell_properties(old, &mut before, None)?;
                props.fmt_change = document::props::PropChange::boxed(revision, before);
            }
            _ if !leaf(prop) => return None,
            "w:tcW" if prop.attr("w:type") == Some("auto") && prop.attr("w:w") == Some("0") && prop.attrs.len() == 2 => (),
            "w:tcW" if prop.attr("w:type") == Some("dxa") => props.width = Some(dxa(prop)?),
            "w:tcW" if prop.attr("w:type") == Some("pct") => props.width_pct = Some(percent(prop)?),
            "w:hMerge" => {
                formatting::leaf(prop, &["w:val"])?;
                if !matches!(prop.attr("w:val"), None | Some("continue" | "restart")) {
                    return None;
                }
            }
            "w:vMerge" => {
                formatting::leaf(prop, &["w:val"])?;
                props.vmerge = match prop.attr("w:val") {
                    Some("restart") => VMerge::Restart,
                    None | Some("continue") => VMerge::Continue,
                    _ => return None,
                }
            }
            "w:noWrap" => {
                props.no_wrap = formatting::flag(prop)?;
                props.no_wrap_set = !props.no_wrap;
            }
            "w:hideMark" => props.hide_mark = formatting::flag(prop)?,
            "w:shd" if props.shading.is_none() && props.shading_record.is_none() => {
                use document::props::CellThemeFill;
                let record = shading_record(prop)?;
                props.shading = record.preview();
                props.shading_record = explicit_shading(record);
                if let Some(slot) = prop.attr("w:themeFill")
                    && let Some(resolved) = props.shading
                {
                    let channel = |key| prop.attr(key).and_then(|text| u8::from_str_radix(text, 16).ok());
                    props.theme_fill = Some(CellThemeFill {
                        slot: CellThemeFill::SLOTS.iter().position(|name| *name == slot)? as u8,
                        resolved,
                        tint: channel("w:themeFillTint"),
                        shade: channel("w:themeFillShade"),
                    });
                }
            }
            "w:vAlign" => props.valign = Some(vertical(formatting::value(prop)?)?),
            "w:textDirection" => {
                let wire = formatting::value(prop)?;
                let direction = TextDirection::from_ooxml(wire);
                // The legacy short tokens select the same writing directions.
                if direction.ooxml() != wire && !matches!(wire, "lr" | "lrV" | "rl" | "rlV" | "tbRlV") {
                    return None;
                }
                props.text_direction = direction;
                props.text_direction_set = direction == TextDirection::Horizontal;
            }
            "w:gridSpan" if prop.attrs.len() == 1 => {
                props.span = prop.attr_u32("w:val").unwrap_or(1).clamp(1, MAX_COLS as u32);
            }
            _ => return None,
        }
    }
    Some(())
}

fn cell_block(
    item: &El,
    blocks: &mut document::Blocks,
    remaining: &mut usize,
    depth: usize,
    nested: usize,
    review: &mut Review,
    paragraph: &mut impl FnMut(&El, &mut Review) -> Option<document::Paragraph>,
) -> Option<()> {
    match item.name.as_str() {
        "w:p" => {
            *remaining = remaining.checked_sub(1)?;
            blocks.push(para_block(paragraph(item, review)?));
        }
        "w:tbl" if depth + 1 >= crate::output::MAX_BLOCK_DEPTH => {
            // Match the codec's writing limit. For otherwise empty single-cell
            // wrappers, keep all leaf paragraphs without growing the call stack.
            let mut inner = item;
            loop {
                let mut children = inner.elements();
                let child = children.next()?;
                if child.name == "w:p" {
                    for line in std::iter::once(child).chain(children) {
                        if line.name != "w:p" {
                            return None;
                        }
                        *remaining = remaining.checked_sub(1)?;
                        blocks.push(para_block(paragraph(line, review)?));
                    }
                    break;
                }
                if children.next().is_some() || !simple(inner) || !matches!(child.name.as_str(), "w:tr" | "w:tc" | "w:tbl") {
                    return None;
                }
                inner = child;
            }
        }
        "w:tbl" => blocks.push(decode(item, remaining, depth + 1, review, paragraph)?),
        "w:sdt" if nested < controls::MAX_DEPTH => {
            let (mut control, inner) = controls::read(item, true)?;
            let start = blocks.len();
            for child in inner.elements() {
                cell_block(child, blocks, remaining, depth, nested + 1, review, paragraph)?;
            }
            if control.showing_placeholder
                && let Some(p) = blocks.get(start)?.as_para()
            {
                control.placeholder_text = controls::placeholder(&p.text);
            }
            controls::wrap_blocks(blocks, start, control)?;
        }
        _ => return None,
    }
    Some(())
}

fn row_properties(item: &El, props: &mut document::props::RowProps, mut review: Option<&mut Review>) -> Option<()> {
    if !item.attrs.is_empty() {
        return None;
    }
    for prop in item.elements() {
        match prop.name.as_str() {
            "w:tblCellSpacing" => props.cell_spacing = Some(dxa(prop).filter(|value| *value >= 0.)?),
            "w:jc" => props.align = Some(formatting::align(formatting::value(prop)?)?),
            "w:tblHeader" => props.header = formatting::flag(prop)?,
            "w:cnfStyle" if props.table_regions.is_none() => props.table_regions = Some(conditional_regions(prop)?),
            "w:cantSplit" => {
                props.cant_split = formatting::flag(prop)?;
                props.allow_split_override = !props.cant_split;
            }
            "w:gridBefore" => props.grid_before = formatting::value(prop)?.parse().ok()?,
            "w:gridAfter" => props.grid_after = formatting::value(prop)?.parse().ok()?,
            "w:wBefore" if prop.attr("w:type") == Some("pct") => props.w_before_pct = Some(percent(prop)?),
            "w:wAfter" if prop.attr("w:type") == Some("pct") => props.w_after_pct = Some(percent(prop)?),
            "w:wBefore" => props.w_before = Some(dxa(prop)?),
            "w:wAfter" => props.w_after = Some(dxa(prop)?),
            "w:trHeight" => {
                formatting::leaf(prop, &["w:val", "w:hRule"])?;
                props.height = Some(formatting::twips(prop.attr("w:val")?)?);
                props.height_rule = match prop.attr("w:hRule") {
                    None | Some("auto") => HeightRule::Auto,
                    Some("exact") => HeightRule::Exact,
                    Some("atLeast") => HeightRule::AtLeast,
                    _ => return None,
                };
            }
            "w:trPrChange" if props.fmt_change.is_none() => {
                let old = super::review::single_snapshot(prop, "w:trPr")?;
                let revision = review.as_deref_mut()?.revision(prop, document::RevisionKind::Format)?;
                let mut before = document::props::RowProps::default();
                row_properties(old, &mut before, None)?;
                props.fmt_change = document::props::PropChange::boxed(revision, before);
            }
            _ => return None,
        }
    }
    Some(())
}

fn row(
    node: &El,
    cols: Option<usize>,
    remaining: &mut usize,
    depth: usize,
    review: &mut Review,
    paragraph: &mut impl FnMut(&El, &mut Review) -> Option<document::Paragraph>,
) -> Option<Row> {
    let mut row = Row::default();
    if !node.attrs.is_empty() {
        let mut ids = [None; 6];
        for (attr, value) in &node.attrs {
            let index = crate::ROW_IDS.iter().position(|&name| name == attr)?;
            if value.len() != 8 || !value.bytes().all(|v| v.is_ascii_hexdigit()) || ids[index].is_some() {
                return None;
            }
            ids[index] = Some(u32::from_str_radix(value, 16).ok()?);
        }
        row.props.office_ids = Some(Box::new(ids));
    }
    let mut occupied = 0usize;
    let mut cells = Vec::new();
    let mut have_row_props = false;
    let mut boundaries = Vec::new();
    for item in node.elements() {
        if item.name == "w:tblPrEx" && !have_row_props && cells.is_empty() && row.props.exceptions.is_none() {
            let mut exception = TableProps::default();
            properties(item, &mut exception, Some(review))?;
            row.props.exceptions = Some(Box::new(exception));
        } else if item.name == "w:trPr" && !have_row_props && cells.is_empty() && simple(item) {
            have_row_props = true;
            row_properties(item, &mut row.props, Some(review))?;
        } else if is_range_marker(&item.name) {
            read_range(item, remaining, review, paragraph, &mut boundaries)?;
        } else {
            let prev = cells.len();
            controls::append(
                item,
                &mut cells,
                0,
                MAX_COLS,
                &mut |el| {
                    let merge = el.child("w:tcPr").and_then(|p| p.child("w:hMerge")).map(|marker| marker.attr("w:val") == Some("restart"));
                    Some((cell(el, remaining, depth, review, paragraph)?, merge))
                },
                |item| item.0.boundary.edit(),
            )?;
            if let Some((cell, _)) = cells.get_mut(prev) {
                super::chunks::insert_boundary(cell.blocks.first_mut()?, &mut boundaries);
            }
            for (cell, _) in &cells[prev..] {
                occupied = occupied.checked_add(cell.span())?;
                if occupied > MAX_COLS {
                    return None;
                }
            }
        }
    }
    if !boundaries.is_empty() {
        close_ranges(&mut cells.last_mut()?.0.blocks, boundaries)?;
    }
    let mut merging = false;
    for (mut cell, horizontal) in cells {
        if merging && horizontal == Some(false) {
            let previous: &mut Cell = row.cells.last_mut()?;
            if !cell.boundary.markers().is_empty() {
                return None;
            }
            previous.props.span = previous.props.span.checked_add(cell.props.span)?;
            if let (Some(first), Some(extra)) = (previous.props.width, cell.props.width) {
                previous.props.width = Some(first + extra);
            }
            if let (Some(first), Some(extra)) = (previous.props.width_pct, cell.props.width_pct) {
                previous.props.width_pct = Some(first + extra);
            }
            let empty = document::Paragraph::new();
            cell.blocks.retain(|block| block.as_para() != Some(&empty));
            previous.blocks.append(&mut cell.blocks);
        } else {
            merging = horizontal == Some(true);
            row.cells.push(cell);
        }
    }
    let occupied = occupied.checked_add(row.props.grid_before as usize)?.checked_add(row.props.grid_after as usize)?;
    (!row.cells.is_empty() && occupied <= MAX_COLS && cols.is_none_or(|n| occupied == n)).then_some(row)
}

/// Keep an outer bookmark or permission anchor in the owning story.
pub(super) fn take_edge_markers(table: &mut El) -> Option<(Vec<super::Node>, Vec<super::Node>)> {
    let edge = |node: &super::Node| matches!(node, super::Node::El(el) if is_range_marker(&el.name));
    let table_content = |node: &super::Node| matches!(node, super::Node::El(el) if matches!(el.name.as_str(), "w:tr" | "w:sdt"));
    if !table.children.iter().any(edge) {
        return Some((Vec::new(), Vec::new()));
    }
    let first = table.children.iter().position(table_content)?;
    let last = table.children.iter().rposition(table_content)?;
    if table.children[first..=last].iter().any(edge) {
        return None;
    }
    let after = table.children.extract_if(last + 1.., |node| edge(node)).collect();
    let before = table.children.extract_if(..first, |node| edge(node)).collect();
    Some((before, after))
}

fn read_range(
    marker: &El,
    remaining: &mut usize,
    review: &mut Review,
    paragraph: &mut impl FnMut(&El, &mut Review) -> Option<document::Paragraph>,
    pending: &mut Vec<document::InlineObject>,
) -> Option<()> {
    *remaining = remaining.checked_sub(1)?;
    let wrapped = super::range_wrapper(marker.clone());
    pending.extend(paragraph(&wrapped, review)?.objects);
    Some(())
}

fn close_ranges(blocks: &mut document::Blocks, pending: Vec<document::InlineObject>) -> Option<()> {
    if !pending.is_empty() {
        let paragraph = super::chunks::edge_paragraph(blocks.last_mut()?, true)?;
        for object in pending {
            paragraph.push_object(object, &Default::default());
        }
    }
    Some(())
}

fn is_range_marker(name: &str) -> bool {
    matches!(name, "w:bookmarkStart" | "w:bookmarkEnd" | "w:permStart" | "w:permEnd")
}

#[derive(Clone, Copy)]
enum ImportedGrid {
    Absent,
    NeedsWidths,
    Explicit(usize),
}

impl ImportedGrid {
    fn read_widths(widths: &[f32]) -> Self {
        if !widths.is_empty() && widths.iter().all(|width| *width > 0.) { Self::Explicit(widths.len()) } else { Self::NeedsWidths }
    }

    fn columns(self) -> Option<usize> {
        match self {
            Self::Absent | Self::NeedsWidths => None,
            Self::Explicit(columns) => Some(columns),
        }
    }
}

pub(super) fn decode(
    node: &El,
    remaining: &mut usize,
    depth: usize,
    review: &mut Review,
    paragraph: &mut impl FnMut(&El, &mut Review) -> Option<document::Paragraph>,
) -> Option<Arc<Block>> {
    if depth >= crate::output::MAX_BLOCK_DEPTH || !simple(node) {
        return None;
    }
    let mut table = Table::default();
    // A converted DOC can have an explicit grid with no widths. Use the
    // same inference as for an absent grid, but still reject a second grid.
    let mut grid = ImportedGrid::Absent;
    for (i, item) in node.elements().enumerate() {
        match item.name.as_str() {
            "w:tblPr" if i == 0 => properties(item, &mut table.props, Some(review))?,
            "w:tblGrid" if simple(item) && matches!(grid, ImportedGrid::Absent) && table.rows.is_empty() => {
                for col in item.elements() {
                    if table.grid.len() >= MAX_COLS || col.name != "w:gridCol" || col.attrs.len() != 1 || !leaf(col) {
                        return None;
                    }
                    table.grid.push(measure(col).unwrap_or(0.));
                }
                grid = ImportedGrid::read_widths(&table.grid);
            }
            "w:tr" | "w:sdt" => {
                let columns = grid.columns();
                controls::append(
                    item,
                    &mut table.rows,
                    0,
                    MAX_ROWS,
                    &mut |el| (el.name == "w:tr").then(|| row(el, columns, remaining, depth, review, paragraph)).flatten(),
                    |row| row.boundary.edit(),
                )?;
            }
            _ => return None,
        }
    }
    if matches!(grid, ImportedGrid::Absent | ImportedGrid::NeedsWidths) {
        // A grid with missing or invalid widths is inferred from the widest row. Cell widths, when
        // present, apply across their spans and define the initial tracks.
        for row in &table.rows {
            let mut column = row.props.grid_before as usize;
            for cell in &row.cells {
                let end = column + cell.span();
                if table.grid.len() < end {
                    table.grid.resize(end, 0.0);
                }
                if let Some(width) = cell.props.width {
                    let track = width / cell.span() as f32;
                    for item in &mut table.grid[column..end] {
                        *item = item.max(track);
                    }
                }
                column = end;
            }
            let end = column + row.props.grid_after as usize;
            if table.grid.len() < end {
                table.grid.resize(end, 0.0);
            }
        }
        let fallback = table.props.width.map_or(72., |width| width / table.grid.len().max(1) as f32);
        for width in &mut table.grid {
            if *width < 6.0 {
                *width = fallback.max(6.0);
            }
        }
    }
    (!table.rows.is_empty()).then(|| Arc::new(Block::Grid(table)))
}

fn indentation(node: &El) -> Option<(Option<f32>, Option<TableIndent>)> {
    formatting::leaf(node, &["w:w", "w:type"])?;
    let kind = match node.attr("w:type") {
        Some("dxa") => return Some((Some(dxa(node)?), None)),
        None => TableIndentKind::Unspecified,
        Some("nil") => TableIndentKind::Zero,
        Some("pct") => TableIndentKind::Percent,
        Some("auto") => TableIndentKind::Auto,
        _ => return None,
    };
    let value = formatting::optional(node.attr("w:w"), |value| value.parse().ok())?;
    let detail = TableIndent { kind, value };
    Some((detail.points(), Some(detail)))
}

pub(super) fn dxa(node: &El) -> Option<f32> {
    super::formatting::leaf(node, &["w:w", "w:type"])?;
    if node.attr("w:type")? != "dxa" {
        return None;
    }
    super::formatting::twips(node.attr("w:w")?)
}

pub(super) fn full_margins(node: &El) -> Option<[f32; 4]> {
    Some(margins(node)?.map(|value| value.unwrap_or_default()))
}

fn percent(node: &El) -> Option<f32> {
    formatting::leaf(node, &["w:w", "w:type"])?;
    percentage_value(node.attr("w:w")?)
}

// Transitional files use integer fiftieths of a percent. An explicit "%"
// suffix denotes a decimal percentage, including in strict Word packages.
fn percentage_value(raw: &str) -> Option<f32> {
    let Some(text) = raw.strip_suffix('%') else {
        return formatting::measure(raw, 50., 0, 25_000);
    };
    let (whole, fraction) = text.split_once('.').map_or((text, None), |(a, b)| (a, Some(b)));
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !fraction.is_none_or(digits) {
        return None;
    }
    let value = text.parse::<f32>().ok()?;
    (0.0..=500.0).contains(&value).then_some(value)
}

fn margins(node: &El) -> Option<[Option<f32>; 4]> {
    if !node.attrs.is_empty() {
        return None;
    }
    let mut sides = [None; 4];
    for edge in node.elements() {
        let index = match edge.name.as_str() {
            "w:top" => 0,
            "w:left" | "w:start" => 1,
            "w:bottom" => 2,
            "w:right" | "w:end" => 3,
            _ => return None,
        };
        if sides[index].replace(dxa(edge)?).is_some() {
            return None;
        }
    }
    Some(sides)
}

pub(super) fn vertical(value: &str) -> Option<document::props::VAlign> {
    use document::props::VAlign;
    Some(match value {
        "top" => VAlign::Top,
        "center" => VAlign::Center,
        "bottom" => VAlign::Bottom,
        _ => return None,
    })
}

pub(super) fn resolve_default_margins<'a>(styles: &document::StyleSheet, blocks: impl Iterator<Item = &'a mut Arc<Block>>) {
    let default_has_insets =
        styles.styles.iter().any(|style| style.is_normal_table() && style.table.as_ref().is_some_and(|table| table.cell_margins.is_some()));
    if default_has_insets {
        return;
    }
    for block in blocks {
        fill_margins(block);
    }
}

fn fill_margins(block: &mut Arc<Block>) {
    if !matches!(block.as_ref(), Block::Grid(_)) {
        return;
    }
    let Block::Grid(table) = Arc::make_mut(block) else { return };
    if table.props.style.is_none() {
        table.props.cell_margins.get_or_insert([0.; 4]);
    }
    if let Some(change) = &mut table.props.fmt_change
        && change.edit.previous.style.is_none()
    {
        change.edit.previous.cell_margins.get_or_insert([0.; 4]);
    }
    for child in table.rows.iter_mut().flat_map(|row| &mut row.cells).flat_map(|cell| &mut cell.blocks) {
        fill_margins(child);
    }
}

#[cfg(test)]
mod tests {
    use document::RevisionKind;
    use opc::{PackageOut, RelsOut};

    #[test]
    fn percentage_syntax_uses_the_right_scale_and_rejects_non_finite_data() {
        for (raw, expected) in [("83.4%", 83.4), ("1665", 33.3), ("500%", 500.), ("0000%", 0.), ("25000", 500.)] {
            assert_eq!(super::percentage_value(raw), Some(expected));
        }
        for raw in ["-1%", "500.1%", "25001", "2e2%", "%", "33.%", "NaN%", "1.2.3%", "33.5", "1%%"] {
            assert_eq!(super::percentage_value(raw), None, "{raw}");
        }
    }
    #[test]
    fn percentage_widths_survive_for_tables_rows_and_cells() {
        let mut pkg = PackageOut::default();
        let mut relationships = RelsOut::default();
        relationships.add("officeDocument", "word/document.xml", false);
        pkg.rels("", &relationships);
        let xml = format!(
            r#"<w:document xmlns:w="{}"><w:body><w:tbl>
            <w:tblPr><w:tblW w:w="92.5%" w:type="pct"/></w:tblPr>
            <w:tr><w:tblPrEx><w:tblW w:w="75%" w:type="pct"/></w:tblPrEx>
            <w:tc><w:tcPr><w:tcW w:w="33.3%" w:type="pct"/></w:tcPr><w:p/></w:tc>
            <w:tc><w:tcPr><w:tcW w:w="3335" w:type="pct"/></w:tcPr><w:p/></w:tc>
            </w:tr></w:tbl><w:p/></w:body></w:document>"#,
            super::super::NS
        );
        pkg.xml_part("word/document.xml", crate::Flavor::Document.main_content_type(), xml.into_bytes());
        let original = crate::input::read(&pkg.finish().unwrap()).unwrap();
        let encoded = crate::output::write_as(&original, crate::Flavor::Document).unwrap().unwrap();
        let reopened = crate::input::read(&encoded).unwrap();
        for model in [&original, &reopened] {
            let table = model.body[0].as_table().unwrap();
            assert_eq!(table.props.width_pct, Some(92.5));
            let row = &table.rows[0];
            assert_eq!(row.props.exceptions.as_deref().unwrap().width_pct, Some(75.));
            assert_eq!(row.cells[0].props.width_pct, Some(33.3));
            assert_eq!(row.cells[1].props.width_pct, Some(66.7));
        }
    }

    #[test]
    fn themed_cell_uses_the_source_slot_until_recolored() {
        let mut pkg = PackageOut::default();
        let mut roots = RelsOut::default();
        roots.add("officeDocument", "word/document.xml", false);
        pkg.rels("", &roots);
        let xml = format!(
            r#"<w:document xmlns:w="{}"><w:body><w:tbl><w:tr><w:tc><w:tcPr>
            <w:shd w:val="clear" w:fill="901122" w:themeFill="accent2" w:themeFillTint="AB"/><w:noWrap w:val="0"/>
            </w:tcPr><w:p/></w:tc></w:tr></w:tbl><w:p/></w:body></w:document>"#,
            super::super::NS
        );
        pkg.xml_part("word/document.xml", crate::Flavor::Document.main_content_type(), xml.into_bytes());
        let mut doc = crate::input::read(&pkg.finish().unwrap()).unwrap();
        let again = |doc: &crate::Document| {
            let bytes = crate::output::write_as(doc, crate::Flavor::Document).unwrap().unwrap();
            let saved = crate::input::read(&bytes).unwrap();
            saved.body[0].as_table().unwrap().rows[0].cells[0].props.clone()
        };
        let original = again(&doc);
        assert!(original.no_wrap_set && !original.no_wrap);
        let source = original.theme_fill.unwrap();
        assert_eq!((source.slot, source.tint), (5, Some(171)));
        let document::Block::Grid(table) = std::sync::Arc::make_mut(&mut doc.body[0]) else { panic!() };
        let changed = Some(document::Rgb(9, 8, 7));
        table.rows[0].cells[0].props.shading = changed;
        let saved = again(&doc);
        assert_eq!(saved.shading, changed);
        assert_eq!(saved.theme_fill, None);
    }

    #[test]
    fn table_format_changes_keep_the_old_layout_after_save() {
        let mut pkg = PackageOut::default();
        let mut roots = RelsOut::default();
        roots.add("officeDocument", "word/document.xml", false);
        pkg.rels("", &roots);
        let xml = format!(
            r#"<w:document xmlns:w="{}"><w:body><w:tbl><w:tblPr>
            <w:tblW w:type="dxa" w:w="2160"/>
            <w:tblPrChange w:id="5" w:author="Editor"><w:tblPr><w:tblW w:type="dxa" w:w="1440"/></w:tblPr></w:tblPrChange>
            </w:tblPr><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl><w:p/></w:body></w:document>"#,
            super::super::NS,
        );
        pkg.xml_part("word/document.xml", crate::Flavor::Document.main_content_type(), xml.into_bytes());
        let bytes = pkg.finish().unwrap();
        let initial = crate::input::read(&bytes).unwrap();
        let saved = crate::output::write_as(&initial, crate::Flavor::Document).unwrap().unwrap();
        let reopened = crate::input::read(&saved).unwrap();
        for model in [&initial, &reopened] {
            let table = model.body[0].as_table().unwrap();
            let history = table.props.fmt_change.as_ref().unwrap();
            assert_eq!(table.props.width, Some(108.));
            assert_eq!(history.edit.previous.width, Some(72.));
            assert_eq!(history.edit.previous.cell_margins, Some([0.; 4]));
            assert_eq!(model.revisions[history.edit.revision as usize].kind, RevisionKind::Format);
            assert_eq!(model.revisions[history.edit.revision as usize].author, "Editor");
        }
    }
}

#[cfg(test)]
mod diagonal_and_boundary_tests {
    use document::{
        InlineObject,
        props::{Border, BorderStyle, Rgb},
    };
    use opc::{PackageOut, RelsOut};

    fn read(body: &str) -> Option<crate::Document> {
        let mut package = PackageOut::default();
        let mut rels = RelsOut::default();
        rels.add("officeDocument", "word/document.xml", false);
        package.rels("", &rels);
        let xml = format!("<w:document xmlns:w=\"{}\"><w:body>{body}</w:body></w:document>", super::super::NS);
        package.xml_part("word/document.xml", crate::Flavor::Document.main_content_type(), xml.into_bytes());
        crate::input::read(&package.finish().unwrap())
    }

    #[test]
    fn diagonal_border_record_preserves_both_directions_and_rejects_duplicates() {
        let borders = r#"<w:tl2br w:val="double" w:sz="12" w:color="112233"/><w:tr2bl w:val="nil" w:sz="0"/><w:left w:val="single" w:sz="8"/>"#;
        let body = |borders| {
            format!(
                r#"<w:tbl><w:tr><w:tc><w:tcPr><w:tcBorders>{borders}</w:tcBorders></w:tcPr>
            <w:p><w:r><w:t>Cell text</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>"#
            )
        };
        let document = read(&body(borders)).unwrap();
        let bytes = crate::output::write_as(&document, crate::Flavor::Document).unwrap().unwrap();
        let reopened = crate::input::read(&bytes).unwrap();
        let read_cell = |document: &crate::Document| document.body[0].as_table().unwrap().rows[0].cells[0].props.clone();
        let before = read_cell(&document);
        assert_eq!(before, read_cell(&reopened));
        assert_eq!(before.borders.unwrap().outer[3], Some(Border::single(1.0)));
        let diagonal = before.diagonal_borders.unwrap();
        assert_eq!(diagonal.top_left_to_bottom_right.unwrap().color, Some(Rgb(0x11, 0x22, 0x33)));
        assert_eq!(diagonal.top_right_to_bottom_left.unwrap().style, BorderStyle::None);
        let duplicate = format!(r#"{borders}<w:tl2br w:val="single"/>"#);
        assert!(read(&body(&duplicate)).is_none());
    }

    #[test]
    fn bookmarks_at_table_row_and_cell_edges_keep_their_owners() {
        let doc = read(
            r#"<w:tbl><w:bookmarkStart w:id="1" w:name="TableMark"/><w:tr>
            <w:bookmarkStart w:id="2" w:name="RowMark"/>
            <w:tc><w:bookmarkStart w:id="3" w:name="CellMark"/><w:p><w:r><w:t>Marked text</w:t></w:r></w:p>
            <w:bookmarkEnd w:id="3"/></w:tc><w:bookmarkEnd w:id="2"/></w:tr><w:bookmarkEnd w:id="1"/></w:tbl><w:p/>"#,
        )
        .unwrap();
        let para = &doc.body[0].as_table().unwrap().rows[0].cells[0].blocks[0].as_para().unwrap();
        assert_eq!(
            para.objects
                .iter()
                .filter_map(|obj| match obj {
                    InlineObject::BookmarkStart { name } => Some(name.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            ["TableMark", "RowMark", "CellMark"],
        );
        assert_eq!(para.objects.iter().filter(|obj| matches!(obj, InlineObject::BookmarkEnd { .. })).count(), 3);
    }
}
