//! Row-level table settings and colors whose strokes depend on the final grid.
use super::*;
use skaf_docs_model::{
    props::TableProps,
    styles::{PartSet, part_borders},
};

pub(super) type Colors = [Option<Rgb>; 4];
pub(super) type Overrides = Vec<(usize, Vec<Colors>)>;

impl Mark {
    pub(super) fn row_settings(&mut self, base: &TableProps, indent: Option<f32>) -> Option<()> {
        if self.bidi.is_some_and(|v| v != base.bidi_visual) || self.placement != base.float {
            return None;
        }
        let mut change = TableProps::default();
        if (self.preferred_width.is_some() || self.preferred_pct.is_some())
            && (self.preferred_width, self.preferred_pct) != (base.width, base.width_pct)
        {
            change.width = self.preferred_width;
            change.width_pct = self.preferred_pct;
        }
        change.align = self.align.filter(|a| Some(*a) != base.align);
        change.indent = indent.filter(|i| Some(*i) != base.indent);
        change.borders = self.borders.filter(|b| Some(*b) != base.borders);
        if let Some(fixed) = self.fixed.filter(|v| *v != base.fixed) {
            change.fixed = fixed;
            change.explicit_autofit = !fixed;
        }
        if change != TableProps::default() {
            self.row.exceptions = Some(Box::new(change));
        }
        Some(())
    }

    pub(super) fn edge_colors(&mut self, side: usize, bytes: &[u8]) -> Option<()> {
        let (length, data) = bytes.split_first()?;
        if usize::from(*length) != data.len() || !data.len().is_multiple_of(4) || data.len() > 63 * 4 {
            return None;
        }
        for (i, &raw) in data.as_chunks::<4>().0.iter().enumerate() {
            let color = rgb(raw)?;
            let cell = &mut self.cells(i as u8, i as u8 + 1)?[0];
            let stroke = cell.borders.as_mut().and_then(|b| edges(b)[side].as_mut());
            let pending = if let Some(found) = stroke {
                found.color = color;
                None
            } else {
                color
            };
            if pending.is_some() && self.colors.len() <= i {
                self.colors.resize(i + 1, [None; 4]);
            }
            if let Some(c) = self.colors.get_mut(i) {
                c[side] = pending;
            }
        }
        Some(())
    }
}

fn edges(b: &mut Borders) -> [&mut Option<Border>; 4] {
    crate::properties::word_border_order(b)
}

// Defer only colors that lacked a cell stroke. Until the table closes we
// cannot distinguish inside lines from outside lines or know the last row.
pub(super) fn finish(table: &mut Table, pending: Overrides, sheet: Option<&skaf_docs_model::StyleSheet>) -> Option<()> {
    if pending.is_empty() {
        return Some(());
    }
    let style = table.props.style.as_deref().and_then(|name| sheet?.table_style(name));
    let mut defaults = style.as_ref().and_then(|s| s.parts.borders).unwrap_or_default();
    if let Some(b) = table.props.borders {
        defaults.overlay(&b);
    }
    let height = table.rows.len();
    let mut formats = Vec::new();
    for (r, colors) in pending {
        let row = table.rows.get_mut(r)?;
        let row_override = row.props.exceptions.as_deref().and_then(|p| p.borders);
        let width = row.cells.len();
        let mut column = 0;
        for (c, cell) in row.cells.iter_mut().enumerate() {
            let Some(tints) = colors.get(c) else { break };
            let start = column;
            let span = cell.props.span as usize;
            column += span;
            if tints.iter().all(Option::is_none) {
                continue;
            }
            let outline = |lines: Borders| {
                let mut edges = Borders::default();
                edges.outer[0] = if r == 0 { lines.outer[0] } else { lines.seams[0] };
                edges.outer[2] = if r + 1 == height { lines.outer[2] } else { lines.seams[0] };
                edges.outer[3] = if c == 0 { lines.outer[3] } else { lines.seams[1] };
                edges.outer[1] = if c + 1 == width { lines.outer[1] } else { lines.seams[1] };
                edges
            };
            let mut stroke = outline(defaults);
            if let Some(s) = &style {
                let bands = (s.parts.band_size.unwrap_or_default(), s.parts.col_band_size.unwrap_or_default());
                let set = PartSet::of_cell(&table.props.look, bands, (r, height), (start, span, table.grid.len()))
                    .with_declared(row.props.table_regions, cell.props.table_regions);
                formats.clear();
                formats.extend(set.iter().filter_map(|part| s.part(part).borders.map(|b| (part, b))));
                let mut conditional = part_borders(&formats, (r, height), (c == 0, c + 1 == width));
                if c != 0 {
                    conditional.outer[3] = conditional.seams[1];
                }
                if c + 1 != width {
                    conditional.outer[1] = conditional.seams[1];
                }
                stroke.overlay(&conditional);
            }
            if let Some(borders) = row_override {
                stroke.overlay(&outline(borders));
            }
            let mut local = cell.props.borders.unwrap_or_default();
            for ((target, source), &tint) in edges(&mut local).into_iter().zip(edges(&mut stroke)).zip(tints) {
                if let (None, Some(mut border), Some(rgb)) = (*target, *source, tint) {
                    border.color = Some(rgb);
                    *target = Some(border);
                }
            }
            if local != Borders::default() {
                cell.props.borders = Some(local);
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row() -> Mark {
        Mark { inside: true, row_end: true, grid: vec![80.], ..Mark::default() }
    }

    #[test]
    fn later_row_changes_survive_editable_export() {
        let mut tables = Tables::default();
        let mut doc = skaf_docs_model::Document::new();
        doc.body.clear();
        let base = Mark {
            fixed: Some(true),
            preferred_width: Some(80.),
            align: Some(Align::Left),
            borders: Some(Borders::all(Border::single(1.))),
            ..row()
        };
        let mut middle = Mark { fixed: Some(false), preferred_pct: Some(50.), preferred_indent: Some(12.), align: Some(Align::Right), ..row() };
        middle.borders = Some(Borders { seams: [Some(Border::single(2.)), None], ..Default::default() });
        middle.property(0xd61a, &[4, 1, 2, 3, 0], false).unwrap();
        let mut last = row();
        last.property(0xd61c, &[4, 4, 5, 6, 0], false).unwrap();
        for mark in [base, middle, last] {
            tables.paragraph(Paragraph::new(), mark, true, &mut doc.body).unwrap();
        }
        tables.end(&mut doc.body).unwrap();
        let copy = skaf_docs_docx::read(&skaf_docs_docx::write(&doc).unwrap()).unwrap();
        for document in [&doc, &copy] {
            let t = document.body[0].as_table().unwrap();
            assert!(t.props.fixed);
            assert_eq!(t.props.width, Some(80.));
            let overrides = t.rows[1].props.exceptions.as_ref().unwrap();
            assert_eq!(overrides.width_pct, Some(50.));
            assert_eq!(overrides.align, Some(Align::Right));
            assert_eq!(overrides.indent, Some(12.));
            assert!(overrides.explicit_autofit);
            assert!(t.rows[2].props.exceptions.is_none());
            let top = t.rows[1].cells[0].props.borders.unwrap().outer[0].unwrap();
            assert_eq!(top.metrics.width, 2.);
            assert_eq!(top.color, Some(Rgb(1, 2, 3)));
            assert_eq!(t.rows[2].cells[0].props.borders.unwrap().outer[2].unwrap().color, Some(Rgb(4, 5, 6)));
        }
    }

    #[test]
    fn merged_cells_take_the_outer_color_and_obey_explicit_strokes() {
        let mut mark = Mark { grid: vec![24., 56.], continuations: 2, borders: Some(Borders::all(Border::single(2.))), ..row() };
        mark.property(0xd61d, &[8, 1, 1, 1, 0, 2, 3, 4, 0], false).unwrap();
        mark.property(0xd61a, &[4, 9, 9, 9, 0], false).unwrap();
        mark.property(0xd62f, &[11, 0, 1, 1, 7, 8, 9, 0, 8, 1, 0, 0], false).unwrap();
        let mut tables = Tables::default();
        let mut blocks = Vec::new();
        tables.paragraph(Paragraph::new(), Mark { inside: true, ..Default::default() }, true, &mut blocks).unwrap();
        tables.paragraph(Paragraph::new(), mark, true, &mut blocks).unwrap();
        tables.end(&mut blocks).unwrap();
        let cells = &blocks[0].as_table().unwrap().rows[0].cells;
        assert_eq!(cells.len(), 1);
        let b = cells[0].props.borders.unwrap();
        assert_eq!(b.outer[1].unwrap().color, Some(Rgb(2, 3, 4)));
        assert_eq!(b.outer[0].unwrap().color, Some(Rgb(7, 8, 9)));
    }

    #[test]
    fn invalid_color_sequences_fail_and_automatic_cancels_an_earlier_tint() {
        let mut m = row();
        for bytes in [&[4, 1, 2, 3][..], &[4, 1, 2, 3, 1], &[3, 1, 2, 3, 0], &[0; 257]] {
            assert!(m.property(0xd61b, bytes, false).is_none());
        }
        m.property(0xd61b, &[4, 1, 2, 3, 0], false).unwrap();
        m.property(0xd61b, &[4, 0, 0, 0, 255], false).unwrap();
        assert_eq!(m.colors[0], [None; 4]);
    }
}
