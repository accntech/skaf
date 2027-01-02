use anyhow::{Result, anyhow};
use hayro::{
    RenderCache, RenderSettings, hayro_interpret::InterpreterSettings, hayro_syntax::Pdf,
    vello_cpu::color::palette::css::WHITE,
};
use skaf_sheets_engine::{CellMerge, WorkbookSession};

use crate::render::sheets::print_preview::{PICTURE_SIDE_LIMIT, sheet_range_picture_pdf};

pub(in crate::render) fn render_sheet_range_png(
    book: WorkbookSession,
    sheet: usize,
    range: CellMerge,
) -> Result<Vec<u8>> {
    let pdf = sheet_range_picture_pdf(book, sheet, range)?;
    let document = Pdf::new(pdf)
        .map_err(|error| anyhow!("Could not read the worksheet picture: {error:?}"))?;
    let page = document
        .pages()
        .first()
        .ok_or_else(|| anyhow!("The worksheet picture is empty."))?;
    let (width, height) = page.render_dimensions();
    let scale = 96. / 72.;
    let pixels = |points: f32| (points * scale).ceil().clamp(1., PICTURE_SIDE_LIMIT as f32) as u16;
    let settings = RenderSettings {
        x_scale: scale,
        y_scale: scale,
        width: Some(pixels(width)),
        height: Some(pixels(height)),
        bg_color: WHITE,
        ..RenderSettings::default()
    };
    Ok(hayro::render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &settings,
    )
    .into_png()?)
}

#[cfg(test)]
mod tests {
    use skaf_sheets_engine::{CellValue, PictureFormat, new_workbook};

    use super::*;

    #[test]
    fn copied_range_raster_inserts_and_reopens_as_a_png_picture() -> Result<()> {
        let mut book = WorkbookSession::open(new_workbook()?.into())?;
        let range = CellMerge {
            first_row: 1,
            last_row: 1,
            first_col: 2,
            last_col: 3,
        };
        let empty = render_sheet_range_png(book.clone(), 0, range)?;
        book.edit_cell(0, 1, 2, CellValue::Text("Budget"))?;
        let png = render_sheet_range_png(book.clone(), 0, range)?;
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_ne!(png, empty);
        book.insert_picture(0, 4, 5, "Budget picture", png)?;
        let reopened = WorkbookSession::open(book.save_bytes()?.into())?;
        let pictures = reopened.worksheet_pictures(0);
        assert_eq!(pictures.len(), 1);
        assert_eq!(pictures[0].name, "Budget picture");
        assert_eq!(pictures[0].anchor, (4, 5));
        assert_eq!(pictures[0].format, PictureFormat::Png);
        assert!(pictures[0].size.0 > pictures[0].size.1);
        Ok(())
    }
}
