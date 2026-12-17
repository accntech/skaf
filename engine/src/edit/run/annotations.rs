use super::*;
use crate::{MarkFile, NoteIcon, Rgb, Style};

pub(super) fn paste_comments(
    doc: &mut craft_pdf::cos::Document,
    cx: &mut EditCtx,
    xfdf: &str,
    page: usize,
    offset: Option<[f64; 2]>,
) -> Result<(), EditError> {
    // Names from the edit's own id generator: unique to this paste within the document.
    let prefix = cx.meta().id;
    let report = baya_pdf_xfdf::import_comments(doc, xfdf, Some(page), Some(&prefix), offset)?;
    if report.comments == 0 {
        return Err(EditError::Invalid("the clipboard holds no comments".into()));
    }
    note_skipped(doc, &report);
    note_actions_dropped(doc, &report);
    Ok(())
}

pub(super) fn add_custom_stamp(
    doc: &mut craft_pdf::cos::Document,
    cx: &mut EditCtx,
    (page, rect): (usize, [f64; 4]),
    name: &str,
    file: &MarkFile,
    author: &str,
    line: &Option<String>,
) -> Result<(), EditError> {
    let src = mark_source(doc, file)?;
    let line = line.as_deref().map(str::trim).filter(|l| !l.is_empty()).map(|l| l.chars().take(crate::MAX_STAMP_LINE).collect::<String>());
    let picture = (src.size.0.max(1.0), src.size.1.max(1.0));
    // A text line adds its band under the picture, and widens the stamp to fit (#1741).
    let (sw, sh) = baya_pdf_annot::custom_stamp_size(picture, line.as_deref());
    let natural = rect[2] == rect[0] && rect[3] == rect[1];
    let rotation = baya_pdf_organize::page_rotation(doc, page)?;
    // The picture as displayed: a quarter turn swaps its sides in user space.
    let (dw, dh) = if matches!(rotation, 90 | 270) { (sh, sw) } else { (sw, sh) };
    let rect = if natural {
        let k = (200.0 / sw.max(sh)).min(1.0);
        let (w, h) = (dw * k, dh * k);
        [rect[0] - w / 2.0, rect[1] - h / 2.0, rect[0] + w / 2.0, rect[1] + h / 2.0]
    } else {
        fit_picture(rect, dw, dh)
    };
    let shape = Shape::CustomStamp { rect, name: name.to_owned(), picture: src.xobject, image: src.image, size: picture, line };
    let style = baya_pdf_annot::Style::default_for(&shape);
    let new = NewAnnotation { page, shape, style, contents: name.to_owned(), author: author.to_owned() };
    let index = baya_pdf_annot::add_annotation(doc, &new, &cx.meta())?;
    baya_pdf_annot::orient_image_stamp(doc, page, index, rotation)?;
    Ok(())
}

pub(super) fn add_model3d(
    doc: &mut craft_pdf::cos::Document,
    cx: &mut EditCtx,
    (page, rect): (usize, [f64; 4]),
    model: &Arc<Vec<u8>>,
    poster: &Option<MarkFile>,
    activation: &baya_pdf_annot::Activation3d,
    name: &str,
) -> Result<(), EditError> {
    // A file that is not a model is refused before its poster is brought in.
    baya_pdf_annot::check_model(model)?;
    let poster = match poster {
        Some(file) => Some(model_poster(doc, rect, file)?),
        None => None,
    };
    let new = baya_pdf_annot::NewModel3d { page, rect, model, activation: *activation, poster, contents: name };
    baya_pdf_annot::add_3d_model(doc, &new, &cx.meta())?;
    Ok(())
}

pub(super) fn replace_text(
    doc: &mut craft_pdf::cos::Document,
    cx: &mut EditCtx,
    page: usize,
    quads: &[[f64; 8]],
    text: &str,
    author: &str,
    (strike, caret): (&Style, &Style),
) -> Result<(), EditError> {
    // One `/NM` each: the strikeout is grouped with the caret, and XFDF names that link by
    // the caret's `/NM` (#2666).
    let (strike_meta, caret_meta) = (cx.meta(), cx.meta());
    baya_pdf_annot::add_text_replacement(
        doc,
        baya_pdf_annot::TextReplacement { page, quads, replacement: text, author, strike, caret, strike_meta: &strike_meta, caret_meta: &caret_meta },
    )?;
    Ok(())
}

pub(super) fn style_annotation(
    doc: &mut craft_pdf::cos::Document,
    cx: &mut EditCtx,
    (page, index): (usize, usize),
    color: Option<Rgb>,
    opacity: Option<f64>,
    width: Option<f64>,
    endings: &Option<Vec<baya_pdf_annot::LineEnding>>,
) -> Result<(), EditError> {
    let meta = cx.meta();
    crate::comments::style_annotation(doc, page, index, baya_pdf_annot::StyleChange { color, opacity, width, endings: endings.clone() }, &meta)?;
    crate::comments::underline::apply(doc, page, index, None)?;
    crate::comments::rectangle::apply(doc, page, index)?;
    Ok(())
}

pub(super) fn set_annotation_info(
    doc: &mut craft_pdf::cos::Document,
    cx: &mut EditCtx,
    page: usize,
    index: usize,
    author: &Option<String>,
    subject: &Option<String>,
    icon: Option<NoteIcon>,
) -> Result<(), EditError> {
    let meta = cx.meta();
    if icon.is_some() {
        crate::comments::restyle_note(doc, page, index, true, |doc| {
            baya_pdf_annot::set_info(doc, page, index, author.as_deref(), subject.as_deref(), icon, &meta)
        })?;
    } else {
        baya_pdf_annot::set_info(doc, page, index, author.as_deref(), subject.as_deref(), None, &meta)?;
    }
    Ok(())
}
