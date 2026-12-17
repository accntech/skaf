use super::*;

pub(super) fn set_field_value(doc: &mut craft_pdf::cos::Document, cx: &mut EditCtx, name: &str, value: &FieldValue) -> Result<(), EditError> {
    let mut set = |doc: &mut craft_pdf::cos::Document, value: &FieldValue| match cx.js.as_mut() {
        Some(js) => baya_pdf_forms::set_value_with(doc, name, value, js),
        None => baya_pdf_forms::set_value(doc, name, value),
    };
    // A date typed by another of an XFA date field's patterns is kept in the first, before
    // the field's format reads it more loosely (`18OCT16` in a `YYYYMMDD|DDMMMYY` field is
    // the 18th of October 2016, not a day of 2018).
    let laid_out = baya_pdf_xfa::xfa_shape(doc).is_some_and(|s| s.laid_out);
    let typed = if laid_out { xfa::typed_date(doc, cx.xfa.as_deref(), name, value) } else { None };
    set(doc, typed.as_ref().unwrap_or(value))?;
    Ok(())
}

pub(super) fn apply_script_changes(
    doc: &mut craft_pdf::cos::Document,
    cx: &mut EditCtx,
    changes: &[baya_pdf_forms::FieldChange],
) -> Result<(), EditError> {
    match cx.js.as_mut() {
        Some(js) => {
            js.invalidate_field_snapshots();
            baya_pdf_forms::apply_script_changes(doc, changes, js)?;
        }
        None => baya_pdf_forms::apply_script_changes(doc, changes, &mut baya_pdf_forms::NoScripts)?,
    }
    Ok(())
}

pub(super) fn xfa_event(doc: &mut craft_pdf::cos::Document, cx: &mut EditCtx, som: &str, activity: &str) -> Result<(), EditError> {
    let tpl = cx.xfa.clone().ok_or_else(|| EditError::Invalid("this is not a laid-out XFA form, or JavaScript is off".into()))?;
    let highlight = cx.highlight();
    let mut run = xfa::XfaRun {
        page_count: cx.pages,
        out: &mut cx.xfa_out,
        datasets: cx.xfa_datasets,
        ran_away: false,
        highlight,
        time_scale: cx.xfa_time_scale,
        answers: std::mem::take(&mut cx.xfa_answers),
        relaid: false,
    };
    let ran = if matches!(activity, "enter" | "exit") {
        xfa::on_focus(doc, &tpl, som, activity, &mut run).map(|changes| changes.is_empty())
    } else {
        xfa::on_event(doc, &tpl, som, activity, &mut run).map(|()| false)
    };
    cx.xfa_datasets = run.datasets;
    cx.xfa_ran_away |= run.ran_away;
    // The next XFA run of a batch starts from the page count this one left.
    cx.pages = run.page_count;
    cx.xfa_relaid |= run.relaid;
    // The next edit of a batch reads the highlight this one's scripts set.
    let on = run.highlight;
    cx.set_highlight(on);
    // A form laid out again changed, whatever its scripts counted.
    cx.xfa_unchanged = ran.map_err(EditError::Invalid)? && !cx.xfa_relaid;
    Ok(())
}

pub(super) fn set_field_image(
    doc: &mut craft_pdf::cos::Document,
    cx: &mut EditCtx,
    edit: &Edit,
    name: &str,
    image: &Arc<Vec<u8>>,
) -> Result<(), EditError> {
    let object = match edit {
        Edit::SetFieldImageTarget { object, .. } => Some(*object),
        _ => None,
    };
    if object.is_some_and(|object| !baya_pdf_forms::fields(doc).iter().any(|f| f.name == name && f.obj == object)) {
        return Err(EditError::Invalid("the selected image field is no longer available".into()));
    }
    // As filling a value does: a read-only field keeps its picture.
    let read_only = |f: &baya_pdf_forms::Field| f.name == name && f.read_only() && object.is_none_or(|object| f.obj == object);
    if baya_pdf_forms::fields(doc).iter().any(read_only) {
        return Err(baya_pdf_forms::FormError::ReadOnly(name.to_owned()).into());
    }
    let (img, _) = embed_image(doc, name, image)?;
    let px = match &*doc.get(img) {
        craft_pdf::cos::Object::Stream(s) => (s.dict.int(b"Width").unwrap_or(1) as u32, s.dict.int(b"Height").unwrap_or(1) as u32),
        _ => (1, 1),
    };
    // An XFA image field keeps the picture in the data too (as Designer saves it), and a
    // laid-out form shows it from there: so only pictures the layout can show, and only
    // for image fields (a laid-out one carries its SOM path; a static form's field name
    // is its path).
    let is_xfa = baya_pdf_xfa::read_packets(doc).ok().flatten().is_some();
    let image_field =
        is_xfa && baya_pdf_forms::fields(doc).iter().any(|f| f.name == name && f.button == Some(baya_pdf_forms::af::ButtonAction::ImportIcon));
    if image_field {
        let Some(content_type) = image_content_type(image) else {
            return Err(EditError::Invalid(format!("{name}: an XFA form keeps a PNG, JPEG, GIF, BMP or TIFF picture; choose one of those")));
        };
        baya_pdf_forms::set_button_icon_target(doc, name, object, img, px)?;
        let som = baya_pdf_xfa::fields_by_som(doc).into_iter().find(|(_, n)| n == name).map(|(s, _)| s).unwrap_or_else(|| name.to_owned());
        // Bindings belong to the template and still apply when scripts are disabled.
        let template = cx.xfa.clone().or_else(|| xfa::template(doc));
        let path = match template.as_deref() {
            Some(tpl) => baya_pdf_xfa::data_path(tpl, &som),
            None => baya_pdf_xfa::som_to_path(&som),
        };
        let r = baya_pdf_xfa::write_data_image(doc, &path, content_type, image, cx.xfa_datasets).map_err(|e| EditError::Write(e.to_string()))?;
        if !r.written && r.warnings.is_empty() {
            return Err(EditError::Write(format!("{name}: the picture could not be written into the form's data")));
        }
        cx.xfa_datasets = r.stream.or(cx.xfa_datasets);
        cx.xfa_out.errors.extend(r.warnings);
        xfa_after_data_change(doc, cx, false)?;
    } else {
        baya_pdf_forms::set_button_icon_target(doc, name, object, img, px)?;
    }
    Ok(())
}

pub(super) fn reset_form(doc: &mut craft_pdf::cos::Document, cx: &mut EditCtx, names: &Option<Vec<String>>) -> Result<(), EditError> {
    if let Some(js) = cx.js.as_mut() {
        baya_pdf_forms::reset_with_formatting(doc, names.as_deref(), js, !cx.defer_reset_callbacks)?;
    } else {
        baya_pdf_forms::reset(doc, names.as_deref())?;
    }
    Ok(())
}

pub(super) fn duplicate_field(doc: &mut craft_pdf::cos::Document, cx: &mut EditCtx, name: &str, pages: &[usize]) -> Result<(), EditError> {
    if baya_pdf_forms::duplicate_field(doc, name, pages)? == 0 {
        return Err(EditError::Form(baya_pdf_forms::FormError::Invalid(format!("{name} is already on those pages"))));
    }
    invalidate_form_script_snapshot(cx);
    Ok(())
}

pub(super) fn set_calculation_order(doc: &mut craft_pdf::cos::Document, cx: &mut EditCtx, names: &[String]) -> Result<(), EditError> {
    baya_pdf_forms::set_calculation_order(doc, names)?;
    if let Some(js) = cx.js.as_mut() {
        js.invalidate_calculations();
    }
    match cx.js.as_mut() {
        Some(js) => baya_pdf_forms::recalculate_with(doc, js)?,
        None => baya_pdf_forms::recalculate(doc)?,
    };
    Ok(())
}

pub(super) fn set_field_script(
    doc: &mut craft_pdf::cos::Document,
    cx: &mut EditCtx,
    name: &str,
    event: &str,
    script: &Option<String>,
) -> Result<(), EditError> {
    baya_pdf_forms::set_field_script(doc, name, event, script.as_deref())?;
    if let Some(js) = cx.js.as_mut() {
        js.invalidate_calculations();
    }
    match cx.js.as_mut() {
        Some(js) => baya_pdf_forms::recalculate_with(doc, js)?,
        None => baya_pdf_forms::recalculate(doc)?,
    };
    Ok(())
}
