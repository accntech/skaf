use super::*;
use crate::{Background, Hairlines, MarkFile, MarkKind, Watermark};

pub(super) fn prepare_text(doc: &mut craft_pdf::cos::Document, cx: &mut EditCtx, page: usize) -> Result<(), EditError> {
    let result = baya_pdf_edit::text::forms::prepare(doc, page)?;
    if result.expanded == 0 && result.repaired_fonts == 0 {
        return Err(EditError::Invalid(
            result.refused.first().cloned().unwrap_or_else(|| "this page has no supported grouped text to prepare".into()),
        ));
    }
    cx.prepared = Some(result);
    Ok(())
}

pub(super) fn add_watermark(
    doc: &mut craft_pdf::cos::Document,
    pages: &[usize],
    settings: &Watermark,
    replace: bool,
    file: &Option<MarkFile>,
) -> Result<(), EditError> {
    let mut s = settings.clone();
    if let Some(f) = file {
        s.source = Some(mark_source(doc, f)?);
    }
    baya_pdf_edit::add_watermark(doc, pages, &s, replace)?;
    Ok(())
}

pub(super) fn add_background(
    doc: &mut craft_pdf::cos::Document,
    pages: &[usize],
    settings: &Background,
    replace: bool,
    file: &Option<MarkFile>,
) -> Result<(), EditError> {
    let mut s = settings.clone();
    if let Some(f) = file {
        s.source = Some(mark_source(doc, f)?);
    }
    baya_pdf_edit::add_background(doc, pages, &s, replace)?;
    Ok(())
}

pub(super) fn remove_marks(doc: &mut craft_pdf::cos::Document, kind: MarkKind) -> Result<(), EditError> {
    let n = baya_pdf_model::pages(doc).len();
    if baya_pdf_edit::remove_marks(doc, &(0..n).collect::<Vec<_>>(), kind)? == 0 {
        return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("there is nothing to remove".into())));
    }
    Ok(())
}

pub(super) fn remove_bates(doc: &mut craft_pdf::cos::Document) -> Result<(), EditError> {
    let n = baya_pdf_model::pages(doc).len();
    if baya_pdf_edit::remove_bates(doc, &(0..n).collect::<Vec<_>>())? == 0 {
        return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid(
                    "there are no marked Bates numbers to remove (ones Baya PDF added as headers and footers without the Bates marker come off with Remove header & footer)"
                        .into(),
                )));
    }
    Ok(())
}

pub(super) fn add_image(
    doc: &mut craft_pdf::cos::Document,
    page: usize,
    rect: Option<[f64; 4]>,
    name: &str,
    bytes: &Arc<Vec<u8>>,
) -> Result<(), EditError> {
    let (image, natural) = embed_image(doc, name, bytes)?;
    let rect = match rect {
        Some(r) => r,
        None => {
            let p = baya_pdf_model::pages(doc).swap_remove(page);
            let (pw, ph) = p.display_size(doc);
            let k = ((pw * 0.8) / natural.0).min((ph * 0.8) / natural.1).min(1.0);
            let (w, h) = (natural.0 * k, natural.1 * k);
            [(pw - w) / 2.0, (ph - h) / 2.0, (pw + w) / 2.0, (ph + h) / 2.0]
        }
    };
    baya_pdf_edit::add_content(doc, page, &AddedContent::Image(baya_pdf_edit::AddedImage::new(rect, image)))?;
    Ok(())
}

pub(super) fn set_qr_code(
    doc: &mut craft_pdf::cos::Document,
    page: usize,
    index: Option<usize>,
    rect: [f64; 4],
    text: &str,
    png: &Arc<Vec<u8>>,
) -> Result<(), EditError> {
    if let Some(index) = index {
        let item = baya_pdf_edit::list_added(doc).into_iter().filter(|item| item.page == page).nth(index);
        if !matches!(item.map(|item| item.content), Some(AddedContent::Image(image)) if image.qr_text.is_some()) {
            return Err(EditError::Invalid("The selected QR code is unavailable.".into()));
        }
    }
    let (image, _) = embed_image(doc, "QR code.png", png)?;
    let mut code = baya_pdf_edit::AddedImage::new(rect, image);
    code.qr_text = Some(text.to_owned());
    let content = AddedContent::Image(code);
    match index {
        Some(index) => baya_pdf_edit::update_content(doc, page, index, &content)?,
        None => {
            baya_pdf_edit::add_content(doc, page, &content)?;
        }
    }
    Ok(())
}

pub(super) fn replace_image(
    doc: &mut craft_pdf::cos::Document,
    page: usize,
    index: usize,
    name: &str,
    bytes: &Arc<Vec<u8>>,
) -> Result<(), EditError> {
    let item = baya_pdf_edit::list_added(doc).into_iter().filter(|a| a.page == page).nth(index);
    let Some(AddedContent::Image(old)) = item.map(|a| a.content) else {
        return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("that item is not an image".into())));
    };
    let (image, _) = embed_image(doc, name, bytes)?;
    baya_pdf_edit::update_content(doc, page, index, &AddedContent::Image(baya_pdf_edit::AddedImage { image, qr_text: None, ..old }))?;
    Ok(())
}

pub(super) fn paste_content(
    doc: &mut craft_pdf::cos::Document,
    page: usize,
    content: &AddedContent,
    file: &Option<(String, Arc<Vec<u8>>)>,
) -> Result<(), EditError> {
    let content = match content {
        AddedContent::Text(_) => content.clone(),
        AddedContent::Image(img) => {
            let Some((name, bytes)) = file else {
                return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("a pasted image needs its picture".into())));
            };
            // The same picture in this document (copied here, pasted here before, or an
            // identical file): drawn again from the one image object rather than stored twice.
            let image = if copy_image::is_picture(doc, img.image, bytes) {
                img.image
            } else {
                match copy_image::added_picture(doc, bytes) {
                    Some(image) => image,
                    None => embed_image(doc, name, bytes)?.0,
                }
            };
            AddedContent::Image(baya_pdf_edit::AddedImage { image, ..img.clone() })
        }
    };
    baya_pdf_edit::add_content(doc, page, &content)?;
    Ok(())
}

pub(super) fn apply_redactions(doc: &mut craft_pdf::cos::Document, cx: &mut EditCtx, pages: &Option<Vec<usize>>) -> Result<(), EditError> {
    let model = baya_pdf_model::pages(doc);
    cx.redaction_marks.extend(
        baya_pdf_redact::marks(doc)
            .into_iter()
            .filter(|m| pages.as_ref().is_none_or(|p| p.contains(&m.page)))
            .filter_map(|m| model.get(m.page).map(|p| (p.obj, m))),
    );
    let report = baya_pdf_redact::apply(doc, pages.as_deref())?;
    cx.redaction_overlays.extend(report.overlays);
    cx.redaction_elsewhere = Some(report.still_holding);
    cx.redaction_identification = report.identification;
    Ok(())
}

pub(super) fn fix_hairlines(doc: &mut craft_pdf::cos::Document, pages: &[usize], settings: &Hairlines) -> Result<(), EditError> {
    let fixed = baya_pdf_edit::fix_hairlines(doc, pages, settings)?;
    if fixed.lines == 0 {
        return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("no hairlines found on those pages".into())));
    }
    Ok(())
}

pub(super) fn rename_ink(doc: &mut craft_pdf::cos::Document, from: &str, to: &str) -> Result<(), EditError> {
    let done = baya_pdf_edit::rename_ink(doc, from, to)?;
    if !done.complete {
        return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid(format!(
            "the rename stopped at a limit or an object it couldn't read, so a colour space may still name the ink {from}; the document was not changed"
        ))));
    }
    if done.spaces == 0 {
        return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid(format!("no colour space names the ink {from}"))));
    }
    Ok(())
}

pub(super) fn convert_colours(
    doc: &mut craft_pdf::cos::Document,
    pages: &[usize],
    settings: &baya_pdf_edit::ConvertColours,
) -> Result<(), EditError> {
    let mut recolour = |doc: &craft_pdf::cos::Document, s: &craft_pdf::cos::Stream, t: baya_pdf_edit::ColourTarget| {
        let target = match t {
            baya_pdf_edit::ColourTarget::Gray => baya_pdf_optimize::ImageTarget::Gray,
            baya_pdf_edit::ColourTarget::Rgb => baya_pdf_optimize::ImageTarget::Rgb,
            baya_pdf_edit::ColourTarget::Cmyk => baya_pdf_optimize::ImageTarget::Cmyk,
        };
        baya_pdf_optimize::recolour_image(doc, s, target)
    };
    let done = baya_pdf_edit::convert_colours(doc, pages, settings, &mut recolour)?;
    if done.colours == 0 && done.images == 0 {
        return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("nothing on those pages needed converting".into())));
    }
    Ok(())
}

pub(super) fn convert_spots_to_process(doc: &mut craft_pdf::cos::Document, inks: &[String]) -> Result<(), EditError> {
    let done = baya_pdf_edit::convert_spots_to_process(doc, inks)?;
    if done.converted() == 0 {
        let why = done.refused.first().map_or_else(
            || "no spot ink to convert was found".to_owned(),
            |r| {
                if r.ink.is_empty() {
                    format!("nothing was converted: {}", r.reason)
                } else {
                    format!("nothing was converted: {} ({})", r.reason, r.ink)
                }
            },
        );
        return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid(why)));
    }
    Ok(())
}
