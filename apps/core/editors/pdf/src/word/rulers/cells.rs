//! Table column borders separate the shaded margins of the adjoining cells.
//! The active cell's paragraph ruler starts inside its margins.
use super::*;

pub(super) fn margins(
    tab: &WordTab,
    index: usize,
    columns: &mut [table::RulerColumn],
) -> Option<[Spec; 2]> {
    let focus = &tab.session.sel.drag.end;
    let (path, row, selected) = focus.path.cell()?;
    let doc = &tab.session.doc;
    let table = doc.table(focus.story, &path)?;
    let mut active = None;
    for (cell, data) in table.rows.get(row)?.cells.iter().enumerate() {
        let start = table.grid_col(row, cell);
        let end = start + data.span();
        let (left, right) = if table.props.bidi_visual {
            (end, start)
        } else {
            (start, end)
        };
        let Some(l) = columns.iter().position(|col| col.line == left) else {
            continue;
        };
        let Some(r) = columns.iter().position(|col| col.line == right) else {
            continue;
        };
        let [_, inset_l, _, inset_r] = skaf_docs::layout::cell_margins(doc, table, row, cell);
        let (x0, x1) = (columns[l].x, columns[r].x);
        let width = (x1 - x0).max(0.);
        let mut inner = [x0 + inset_l, x1 - inset_r];
        if cell == selected {
            let spec = |handle, param, coordinate, initial, opposite: f32| Spec {
                handle,
                param,
                coordinate,
                initial,
                command: "table.cellMargin",
                min: 0.,
                // Keep at least the layout engine's minimum text width.
                max: (width - opposite - 4.).clamp(0., 144.),
            };
            let sides = [
                spec(Handle::CellLeft, "left", inner[0], inset_l, inset_r),
                spec(Handle::CellRight, "right", inner[1], inset_r, inset_l),
            ];
            inner = sides.map(|s| s.coordinate_on(tab, index));
            active = Some(sides);
        }
        columns[l].band.end = inner[0].clamp(x0, x0 + width);
        columns[r].band.start = inner[1].clamp(x0, x0 + width);
    }
    active
}
