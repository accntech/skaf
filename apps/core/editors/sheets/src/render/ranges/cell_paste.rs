use gpui::{Context, WeakEntity, Window};
use gpui_component::menu::{PopupMenu, PopupMenuItem};

use super::{CopiedCells, OfficeView, PasteMode, PasteSettings};

#[derive(Default)]
struct ClipboardChoices {
    cells: bool,
    text: bool,
    widths: bool,
    link: bool,
    picture: bool,
    picture_link: bool,
}

impl ClipboardChoices {
    fn read(view: &OfficeView, cx: &mut Context<OfficeView>, can_paste: bool) -> Self {
        let Some(item) = cx.read_from_clipboard() else {
            return Self::default();
        };
        let raster = item
            .entries()
            .iter()
            .any(OfficeView::is_sheet_clipboard_picture);
        if view.has_pending_clipboard_cut(&item, cx) {
            return Self {
                picture: raster,
                ..Self::default()
            };
        }
        let copied = CopiedCells::from_clipboard(&item);
        let link = copied.as_ref().is_some_and(|cells| cells.origin.is_some())
            && view.clipboard_origin(&item, cx).is_some_and(|origin| {
                origin.editor.entity_id() == cx.entity_id() || origin.path.is_some()
            });
        Self {
            cells: copied.is_some(),
            text: can_paste,
            widths: copied.is_some_and(|cells| !cells.widths.is_empty()),
            link,
            picture: raster || view.copied_picture_source(&item, false, cx).is_some(),
            picture_link: view.copied_picture_source(&item, true, cx).is_some(),
        }
    }
}

pub(in crate::render) fn paste_special_submenu(
    menu: PopupMenu,
    editor: &WeakEntity<OfficeView>,
    can_paste: bool,
    w: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let choices = editor
        .update(cx, |view, cx| ClipboardChoices::read(view, cx, can_paste))
        .unwrap_or_default();
    let editor = editor.clone();
    menu.submenu("Paste Special", w, cx, move |menu, _, _| {
        let setting = |label, mode, available| {
            paste_item(&editor, label, available, move |view, w, cx| {
                view.paste_special_mode(mode, w, cx);
            })
        };
        menu.item(paste_item(
            &editor,
            "Paste",
            can_paste,
            OfficeView::paste_cells,
        ))
        .separator()
        .item(setting("Formulas", PasteMode::Formulas, choices.cells))
        .item(setting(
            "Formulas & Number Formatting",
            PasteMode::FormulasAndNumberFormats,
            choices.cells,
        ))
        .item(setting(
            "Keep Source Formatting",
            PasteMode::All,
            choices.cells,
        ))
        .item(setting(
            "No Borders",
            PasteMode::WithoutBorders,
            choices.cells,
        ))
        .item(setting(
            "Keep Source Column Widths",
            PasteMode::KeepSourceColumnWidths,
            choices.widths,
        ))
        .item(paste_item(
            &editor,
            "Transpose",
            choices.text,
            |view, w, cx| {
                view.paste_special_with_settings(
                    PasteSettings {
                        transpose: true,
                        ..Default::default()
                    },
                    w,
                    cx,
                );
            },
        ))
        .separator()
        .item(setting("Values", PasteMode::Values, choices.text))
        .item(setting(
            "Values & Number Formatting",
            PasteMode::ValuesAndNumberFormats,
            choices.cells,
        ))
        .item(setting(
            "Values & Source Formatting",
            PasteMode::ValuesAndSourceFormatting,
            choices.cells,
        ))
        .separator()
        .item(setting("Formatting", PasteMode::Formats, choices.cells))
        .item(setting("Paste Link", PasteMode::Links, choices.link))
        .item(paste_item(
            &editor,
            "Paste Picture",
            choices.picture,
            OfficeView::paste_sheet_picture,
        ))
        .item(paste_item(
            &editor,
            "Paste Picture Link",
            choices.picture_link,
            OfficeView::paste_sheet_picture_link,
        ))
        .separator()
        .item(paste_item(
            &editor,
            "Paste Special…",
            choices.text,
            OfficeView::show_paste_special,
        ))
    })
}

fn paste_item(
    editor: &WeakEntity<OfficeView>,
    label: &'static str,
    available: bool,
    apply: impl Fn(&mut OfficeView, &mut Window, &mut Context<OfficeView>) + Clone + 'static,
) -> PopupMenuItem {
    let editor = editor.clone();
    PopupMenuItem::new(label)
        .disabled(!available)
        .on_click(move |_, w, cx| {
            let editor = editor.clone();
            let apply = apply.clone();
            w.defer(cx, move |w, cx| {
                let _ = editor.update(cx, |view, cx| apply(view, w, cx));
            });
        })
}

#[cfg(test)]
mod tests {
    use skaf_sheets_engine::{CellStyle, CellValue, WorkbookSession, new_workbook};

    use super::*;
    use crate::{
        document::DraftValue,
        render::ranges::{CellRange, copy_range_with_widths},
    };

    #[test]
    fn values_keep_source_style_without_copying_the_formula() -> anyhow::Result<()> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        book.edit_cell(0, 0, 0, CellValue::Formula("1+2"))?;
        let style = CellStyle {
            fill: Some(0x2468ac),
            ..CellStyle::default()
        };
        book.set_cell_styles(0, vec![(0, 0, style)])?;
        let range = CellRange::new((0, 0), (0, 0));
        let item = copy_range_with_widths(&book, 0, range, |_| None)?;
        let copied = CopiedCells::from_clipboard(&item)
            .ok_or_else(|| anyhow::anyhow!("The copied cells should retain their metadata."))?;
        let settings = PasteSettings {
            mode: PasteMode::ValuesAndSourceFormatting,
            ..Default::default()
        };
        let (edits, last, styles) = copied.paste_with_options((3, 4), settings, &book, 0)?;
        assert_eq!(last, (3, 4));
        assert!(matches!(
            edits.as_slice(),
            [(3, 4, DraftValue::Number(3.0))]
        ));
        assert_eq!(styles.len(), 1);
        assert_eq!(styles[0].2.fill, Some(0x2468ac));
        Ok(())
    }
}
