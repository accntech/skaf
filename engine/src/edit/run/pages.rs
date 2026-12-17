use super::*;

pub(super) fn duplicate_pages(
    doc: &mut craft_pdf::cos::Document,
    cx: &mut EditCtx,
    independent: bool,
    pages: &[usize],
    at: Option<usize>,
) -> Result<(), EditError> {
    // A copy of a page cannot be tied back to the marks an earlier redaction of this edit
    // applied: text put back under a mark would sit on the copy, unchecked. Fail closed.
    if !cx.redaction_marks.is_empty() {
        return Err(EditError::Invalid(
            "a batch that applies redactions can't also copy pages: the copies can't be checked against the marks; the document was not changed"
                .into(),
        ));
    }
    if independent {
        let mut order = pages.to_vec();
        order.sort_unstable();
        order.dedup();
        if let Some(last) = order.last() {
            let src = doc.clone();
            let copied = baya_pdf_organize::import_pages_with(
                doc,
                &src,
                &order,
                at.unwrap_or_else(|| last.saturating_add(1)),
                baya_pdf_organize::FieldConflicts::Rename,
            )?;
            cx.renamed_fields = copied.renamed_fields;
        }
    } else {
        baya_pdf_organize::duplicate_pages(doc, pages, at)?;
    }
    invalidate_form_script_snapshot(cx);
    Ok(())
}

pub(super) fn insert_pages_from(
    doc: &mut craft_pdf::cos::Document,
    cx: &mut EditCtx,
    name: &str,
    bytes: &Arc<Vec<u8>>,
    pages: &Option<Vec<usize>>,
    at: usize,
    field_conflicts: baya_pdf_organize::FieldConflicts,
) -> Result<(), EditError> {
    let src = crate::sources::open_source_into(name, bytes, doc)?;
    let pages = match pages {
        Some(p) => p.clone(),
        None => (0..baya_pdf_organize::page_count(&src)?).collect(),
    };
    // The file's bookmarks come along under one named after it, as in Combine Files.
    let title = std::path::Path::new(name).file_stem().map_or_else(|| name.to_owned(), |s| s.to_string_lossy().into_owned());
    let outcome = baya_pdf_organize::insert_file_pages(doc, &src, &title, &pages, at, field_conflicts)?;
    cx.renamed_fields = outcome.renamed_fields;
    invalidate_form_script_snapshot(cx);
    Ok(())
}

pub(super) fn bookmarks_from_text_styles(
    doc: &mut craft_pdf::cos::Document,
    levels: &[crate::text_style_bookmarks::TextStyle],
) -> Result<(), EditError> {
    if levels.is_empty() {
        return Err(EditError::Invalid("choose a text style for at least one bookmark level".into()));
    }
    // Each line goes to the first level whose style it is in: a style given again, or one
    // within the size tolerance of an earlier level's, would leave its level empty.
    for (i, a) in levels.iter().enumerate() {
        if let Some(j) = levels.iter().skip(i.saturating_add(1)).position(|b| a.matches(b)) {
            let (first, second) = (i.saturating_add(1), i.saturating_add(j).saturating_add(2));
            return Err(EditError::Invalid(format!(
                "bookmark levels {first} and {second} have the same text style: choose a different one for each level"
            )));
        }
    }
    let entries = crate::text_style_bookmarks::headings(doc, levels);
    if entries.is_empty() {
        return Err(EditError::Invalid("no text is set in the chosen styles".into()));
    }
    baya_pdf_organize::add_bookmark_tree(doc, "Untitled", &entries)?;
    Ok(())
}
