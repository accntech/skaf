//! Formatting shared by binary Word and XML import.
use crate::bidi::{is_complex_script, is_rtl_script};
use crate::para::{InlineObject, OBJ};
use crate::styles::{PartSet, StyleKind};
use crate::{CharProps, Paragraph, StyleSheet, Table};
use std::collections::HashMap;

#[derive(Clone, Copy, Default)]
struct Direction {
    rtl: Option<bool>,
    cs: Option<bool>,
}

impl Direction {
    fn overlay(mut self, props: &CharProps) -> Self {
        self.rtl = props.rtl.or(self.rtl);
        self.cs = props.cs.or(self.cs);
        self
    }
    fn force_complex(self) -> bool {
        self.rtl == Some(true) || self.cs == Some(true)
    }
}

#[derive(Default)]
struct Script {
    visible: bool,
    complex: bool,
    rtl: bool,
}

impl Script {
    fn add(&mut self, ch: char) {
        self.visible = true;
        self.rtl |= is_rtl_script(ch);
        self.complex |= is_complex_script(ch);
    }
}

impl StyleSheet {
    /// Resolve conditional character formatting for the logical cells in each row.
    pub fn table_cells_chr(&self, table: &Table) -> Option<Vec<Vec<CharProps>>> {
        let style = self.table_style(table.props.style.as_deref()?)?;
        let bands = (style.parts.band_size.unwrap_or_default(), style.parts.col_band_size.unwrap_or_default());
        let width = table.cols().clamp(1, crate::table::MAX_COLS);
        let mut cache = HashMap::new();
        let rows = table
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let mut column = row.first_grid();
                row.cells
                    .iter()
                    .map(|cell| {
                        let span = cell.span();
                        let set = PartSet::of_cell(&table.props.look, bands, (index, table.rows.len()), (column, span, width));
                        column = column.saturating_add(span);
                        cache
                            .entry(set)
                            .or_insert_with(|| {
                                set.iter().fold(CharProps::default(), |mut merged, part| {
                                    merged.overlay(&style.part(part).chr);
                                    merged
                                })
                            })
                            .clone()
                    })
                    .collect()
            })
            .collect();
        Some(rows)
    }

    /// Preserve Word's script choice when the editor resolves a character style
    /// or detects complex-script text. Only visible field results count as text.
    pub fn mark_runs_as_word_draws_them(&self, para: &mut Paragraph, table: Option<&CharProps>) {
        let mut base = Direction::default().overlay(&self.default_chr);
        if let Some(properties) = table {
            base = base.overlay(properties);
        }
        let style = para.props.style.as_deref().filter(|id| self.get(id).is_some()).unwrap_or("Normal");
        for parent in self.chain(style) {
            if parent.kind == StyleKind::Paragraph {
                base = base.overlay(&parent.chr);
            }
        }

        let mut objects = para.objects.iter();
        let mut offset = 0usize;
        let mut run_styles: HashMap<&str, Direction> = HashMap::new();
        for run in &mut para.runs {
            let end = offset.saturating_add(run.len);
            let text = para.text.get(offset..end).unwrap_or("");
            offset = end;
            let mut script = Script::default();
            for ch in text.chars() {
                if ch == OBJ {
                    if let Some(InlineObject::Field { code: false, result, .. }) = objects.next() {
                        for symbol in result.chars() {
                            script.add(symbol);
                        }
                    }
                } else {
                    script.add(ch);
                }
            }
            if !script.visible || script.rtl {
                continue;
            }
            let mut styled = base;
            if let Some(name) = run.props.style.as_deref() {
                styled = *run_styles.entry(name).or_insert_with(|| {
                    self.chain(name)
                        .into_iter()
                        .filter(|style| matches!(style.kind, StyleKind::Paragraph | StyleKind::Character))
                        .fold(base, |direction, style| direction.overlay(&style.chr))
                });
            }
            let word = base.overlay(&run.props);
            let current = styled.overlay(&run.props);
            let direction = (current.rtl == Some(true), word.rtl == Some(true));
            match direction {
                (true, true) => continue,
                (true, false) => run.props.rtl = Some(false),
                (false, _) => {}
            }
            let needs_complex = word.force_complex();
            let existing = current.cs;
            let apply = match (needs_complex, existing) {
                (true, Some(true)) | (false, Some(false)) => false,
                (true, _) | (false, Some(true)) => true,
                (false, None) => script.complex,
            };
            if apply {
                run.props.cs = Some(needs_complex);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Paragraph, Table, props::CharProps, styles::StyleSheet};

    #[test]
    fn plain_thai_text_does_not_inherit_script_detection_on_import() {
        let sheet = StyleSheet::builtin();
        for (text, expected) in [("ไทย", Some(false)), ("Latin", None), ("ไทย ע", None)] {
            let mut p = Paragraph::with_text(text, CharProps::default());
            sheet.mark_runs_as_word_draws_them(&mut p, None);
            assert_eq!(p.runs[0].props.cs, expected);
        }
    }
    #[test]
    fn direct_direction_takes_precedence_over_character_style() {
        let mut sheet = StyleSheet::builtin();
        let style = sheet.get_mut("Strong").expect("built-in character style");
        style.chr.rtl = Some(true);
        style.chr.cs = Some(true);
        let properties = CharProps { style: Some("Strong".into()), ..CharProps::default() };
        let mut latin = Paragraph::with_text("Guide", properties.clone());
        sheet.mark_runs_as_word_draws_them(&mut latin, None);
        assert_eq!((latin.runs[0].props.rtl, latin.runs[0].props.cs), (Some(false), Some(false)));
        let table = CharProps { rtl: Some(true), ..CharProps::default() };
        let mut table_text = Paragraph::with_text("Guide", properties);
        sheet.mark_runs_as_word_draws_them(&mut table_text, Some(&table));
        assert_eq!((table_text.runs[0].props.rtl, table_text.runs[0].props.cs), (None, None));
    }
    #[test]
    fn a_table_header_overrides_whole_table_character_formatting() {
        let mut sheet = StyleSheet::builtin();
        let style = sheet.get_mut("TableGrid").unwrap();
        style.chr.cs = Some(true);
        style.table.get_or_insert_with(Default::default).header_chr.cs = Some(false);
        let mut table = Table::new(2, 2, 360.0);
        table.props.style = Some("TableGrid".into());
        table.props.look.set(crate::props::TableLookOption::HeaderRow, true);
        let rows = sheet.table_cells_chr(&table).unwrap();
        for (index, row) in rows.into_iter().enumerate() {
            assert_eq!(row.len(), 2);
            assert!(row.into_iter().all(|props| props.cs == Some(index != 0)));
        }
        table.props.style = None;
        assert!(sheet.table_cells_chr(&table).is_none());
    }
}
