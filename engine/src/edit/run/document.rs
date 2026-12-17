use super::*;
use crate::Protection;

pub(super) fn import_data(doc: &mut craft_pdf::cos::Document, cx: &mut EditCtx, name: &str, bytes: &Arc<Vec<u8>>) -> Result<(), EditError> {
    // An XFA form takes XFA data files (XDP, datasets, or a data document) as its data;
    // XFDF, FDF, Acrobat's XML and tables go the usual way.
    let text = (baya_pdf_xfa::read_packets(doc).ok().flatten().is_some()).then(|| decode_data_file(bytes)).flatten();
    match text {
        Some(Ok(text)) if is_xfa_data_file(&text) => {
            let expect_root = cx.xfa.as_ref().and_then(|t| t.root.common.name.to_owned());
            let r = baya_pdf_xfa::import_data(doc, &text, expect_root.as_deref(), cx.xfa_datasets).map_err(|e| EditError::Write(e.to_string()))?;
            cx.xfa_datasets = r.stream.or(cx.xfa_datasets);
            cx.xfa_out.errors.extend(r.warnings);
            cx.xfa_out.console.push(format!("Imported XFA data: {} node(s)", r.nodes));
            xfa_after_data_change(doc, cx, true)?;
        }
        Some(Err(why)) if !bytes[..bytes.len().min(1024)].windows(5).any(|w| w == b"%PDF-") => return Err(EditError::Invalid(why)),
        _ => {
            // A PDF with bytes before its header, within the 1,024 the reader allows, is read
            // as a PDF when it is not a data file. A file the PDF reader cannot open keeps
            // the data importer's error.
            let mut data = doc.clone();
            match baya_pdf_xfdf::import(&mut data, bytes) {
                Ok(report) => {
                    // The importer hands back what the form refused. When that is all the
                    // file gave, nothing was imported: say so, and leave the document
                    // (and its Undo and Redo) as it was.
                    if report.fields == 0 && report.comments == 0 && !report.rejected.is_empty() {
                        return Err(baya_pdf_xfdf::DataError::Refused(listed_names(&report.rejected)).into());
                    }
                    note_skipped(&mut data, &report);
                    note_actions_dropped(&mut data, &report);
                    note_rejected(&mut data, &report);
                    *doc = data;
                }
                Err(e) if bytes[..bytes.len().min(1024)].windows(5).any(|w| w == b"%PDF-") => match comment_source(bytes) {
                    Ok(src) => import_pdf_comments(doc, &src)?,
                    Err(SourceProblem::Unreadable(_)) => return Err(e.into()),
                    Err(p) => return Err(EditError::Source(format!("{name}: {p}"))),
                },
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(())
}

pub(super) fn flatten(doc: &mut craft_pdf::cos::Document, cx: &mut EditCtx, comments: bool, fields: bool) -> Result<(), EditError> {
    // An XFA form's fields baked into the pages: the XFA goes too, or Adobe's viewers
    // would lay the form out again from its template over the baked pages. A dynamic
    // form that was never laid out keeps its XFA: without it only placeholders remain.
    let shape = (fields).then(|| baya_pdf_xfa::xfa_shape(doc)).flatten();
    let n = baya_pdf_model::pages(doc).len();
    baya_pdf_edit::flatten(doc, &(0..n).collect::<Vec<_>>(), comments, fields)?;
    match shape {
        Some(shape) if shape.strippable() => strip_xfa(doc, cx)?,
        Some(_) => cx.xfa_removed.push("The XFA was kept: this dynamic form was not laid out, so its fields were not baked in".into()),
        None => {}
    }
    Ok(())
}

pub(super) fn xfa_to_static(doc: &mut craft_pdf::cos::Document, cx: &mut EditCtx) -> Result<(), EditError> {
    let Some(shape) = baya_pdf_xfa::xfa_shape(doc) else {
        return Err(EditError::Invalid("this document is not an XFA form".into()));
    };
    if !shape.strippable() {
        return Err(EditError::Invalid("this dynamic XFA form was not laid out, so there is no static form to keep".into()));
    }
    strip_xfa(doc, cx)?;
    Ok(())
}

pub(super) fn protect(doc: &mut craft_pdf::cos::Document, cx: &mut EditCtx, p: &Protection) -> Result<(), EditError> {
    p.validate()?;
    let seed = cx.entropy()?;
    // Without a permissions password nothing is restricted, so the owner password is a
    // random one nobody needs.
    let random_owner = match p.permissions_password {
        Some(_) => String::new(),
        None => cx.entropy()?.iter().map(|b| format!("{b:02x}")).collect(),
    };
    let params = craft_pdf::cos::NewEncryption {
        algorithm: p.algorithm,
        user_password: p.open_password.as_deref().unwrap_or(""),
        owner_password: p.permissions_password.as_deref().unwrap_or(&random_owner),
        permissions: p.permission_bits(),
        encrypt_metadata: p.encrypt_metadata,
        seed,
    };
    // RC4-40 and RC4-128 are refused by `set_encryption` (RFC 7465); the legacy
    // entry point is only for a file that must stay readable by a reader without AES.
    if params.algorithm.is_legacy() {
        doc.set_encryption_legacy(&params).map_err(|e| EditError::Protection(e.to_string()))?;
    } else {
        doc.set_encryption(&params).map_err(|e| EditError::Protection(e.to_string()))?;
    }
    Ok(())
}

pub(super) fn remove_protection(doc: &mut craft_pdf::cos::Document) -> Result<(), EditError> {
    if doc.output_handler().is_none() {
        return Err(EditError::Protection("the document isn't protected".into()));
    }
    doc.remove_encryption();
    Ok(())
}
