use super::{
    AddedContent, Arc, Edit, EditError, FieldValue, ImageEdit, NewAnnotation, Shape, a11y, copy_image, decode_data_file, embed_image, fit_picture,
    image_content_type, is_xfa_data_file, js, mark_source, measure, model_poster, strip_xfa, unrestricted, xfa, xfa_after_data_change,
};
use crate::ComponentTarget;
use crate::SourceProblem;
use crate::sources::{comment_source, import_pdf_comments};
use craft_pdf::cos::content::Matrix;

mod added_text;
mod annotations;
mod content;
mod document;
mod forms;
mod pages;

/// Whether the opening password allows an edit (§7.6.4.2, Table 22).
pub(crate) fn check_permission(edit: &Edit, p: &craft_pdf::cos::Permissions) -> Result<(), EditError> {
    match edit {
        Edit::DeleteComponents { targets, .. } | Edit::MoveComponents { targets, .. } => {
            for target in targets {
                match target {
                    ComponentTarget::Annotation(_) if !p.annotate() => return Err(EditError::NotPermitted("comments")),
                    ComponentTarget::Annotation(_) => (),
                    _ if !p.modify() => return Err(EditError::NotPermitted("changes to the document")),
                    _ => (),
                }
            }
            Ok(())
        }
        Edit::RotatePages { .. }
        | Edit::DeletePages { .. }
        | Edit::MovePages { .. }
        | Edit::ReversePages { .. }
        | Edit::InsertBlankPage { .. }
        | Edit::DuplicatePages { .. }
        | Edit::DuplicatePagesIndependent { .. }
        | Edit::SpawnTemplate { .. }
        | Edit::SetTemplateHidden { .. }
        | Edit::ReplacePages { .. }
        | Edit::SetPageBox { .. }
        | Edit::SetTransition { .. }
        | Edit::InsertPagesFrom { .. }
        // "Assemble the document: insert, rotate or delete pages and create bookmarks" (Table 22).
        | Edit::AddBookmark { .. }
        | Edit::RenameBookmark { .. }
        | Edit::DeleteBookmark { .. }
        | Edit::MoveBookmark { .. }
        | Edit::SetBookmarkPage { .. }
        | Edit::SetBookmarkColor { .. }
        | Edit::SetBookmarkStyle { .. }
        | Edit::ImportBookmarks { .. }
        | Edit::NumberPages { .. } => {
            if p.assemble() {
                Ok(())
            } else {
                Err(EditError::NotPermitted("page changes"))
            }
        }
        // Creates bookmarks (assembly), and their titles are the document's text, copied out of it
        // (Table 22, bit 5), as an export of it would be.
        Edit::BookmarksFromTextStyles { .. } | Edit::BookmarksFromStructure => {
            if !p.assemble() {
                Err(EditError::NotPermitted("page changes"))
            } else if !p.copy() {
                Err(EditError::NotPermitted("copying text and images"))
            } else {
                Ok(())
            }
        }
        Edit::AddMeasurement(_)
        | Edit::AddAnnotation(_)
        | Edit::AddRoundedRectangle { .. }
        | Edit::AddPrintableNote(_)
        | Edit::PasteComments { .. }
        | Edit::AddCustomStamp { .. }
        | Edit::AddModel3d { .. }
        | Edit::DeleteAnnotation { .. }
        | Edit::SetAnnotationContents { .. }
        | Edit::ReplyToAnnotation { .. }
        | Edit::SetAnnotationStatus { .. }
        | Edit::MarkAnnotation { .. }
        | Edit::ReplaceText { .. }
        | Edit::EraseInk { .. }
        | Edit::LockAnnotation { .. }
        | Edit::SetNotePrintable { .. }
        | Edit::MoveAnnotation { .. }
        | Edit::ReshapeAnnotation { .. }
        | Edit::SetAnnotationPopup { .. }
        | Edit::SetMarkupRange { .. }
        | Edit::TransformNote { .. }
        | Edit::ResizeAnnotation { .. }
        | Edit::SetRectangleRadius { .. }
        | Edit::TransformRectangle { .. }
        | Edit::TransformInk { .. }
        | Edit::StyleAnnotation { .. }
        | Edit::FillAnnotation { .. }
        | Edit::PartOpacity { .. }
        | Edit::FontSizeAnnotation { .. }
        | Edit::BorderColorAnnotation { .. }
        | Edit::BorderShapeAnnotation { .. }
        | Edit::SetAnnotationInfo { .. }
        | Edit::SetMeasurementScale { .. }
        | Edit::MeasurementGroup(_) => {
            if p.annotate() {
                Ok(())
            } else {
                Err(EditError::NotPermitted("comments"))
            }
        }
        Edit::SetFieldValue { .. } | Edit::ResetForm { .. } | Edit::SetFieldImage { .. } | Edit::SetFieldImageTarget { .. } | Edit::ApplyScriptChanges { .. } | Edit::XfaEvent { .. } => {
            if p.fill_forms() {
                Ok(())
            } else {
                Err(EditError::NotPermitted("filling in form fields"))
            }
        }
        Edit::Protect(_) | Edit::RemoveProtection => {
            if unrestricted(p) {
                Ok(())
            } else {
                Err(EditError::NotPermitted("changing security"))
            }
        }
        // Converting the appearances of comments and form fields changes them too, which
        // content changes alone do not allow.
        Edit::ConvertColours { settings, .. } if settings.annotations && !(p.modify() && p.annotate()) => {
            Err(EditError::NotPermitted(if p.modify() { "comments" } else { "changes to the document" }))
        }
        // Spots in the appearances of comments and form fields are converted too.
        Edit::ConvertSpotsToProcess { .. } if !(p.modify() && p.annotate()) => {
            Err(EditError::NotPermitted(if p.modify() { "comments" } else { "changes to the document" }))
        }
        // Converting to PDF/A takes the encryption off (PDF/A forbids it), so on an encrypted
        // document it is a change of security (#3921).
        Edit::ConvertPdfA { .. } => {
            if unrestricted(p) {
                Ok(())
            } else {
                Err(EditError::NotPermitted("removing the encryption, which PDF/A forbids"))
            }
        }
        Edit::SetInfo { .. }
        | Edit::AddHeaderFooter { .. }
        | Edit::UpdateHeaderFooter { .. }
        | Edit::AddPrinterMarks { .. }
        | Edit::AddWatermark { .. }
        | Edit::AddBackground { .. }
        | Edit::RemoveMarks { .. }
        | Edit::RemoveBates
        | Edit::AddField { .. }
        | Edit::ApplyRedactions { .. }
        | Edit::AddText { .. }
        | Edit::AddImage { .. }
        | Edit::SetQrCode { .. }
        | Edit::UpdateContent { .. }
        | Edit::MoveObjects { .. }
        | Edit::DeleteObjects { .. }
        | Edit::DeleteContent { .. }
        | Edit::ReplaceImage { .. }
        | Edit::PasteContent { .. }
        | Edit::PasteObjects { .. }
        | Edit::ClearRedactions
        | Edit::RemoveHidden { .. }
        | Edit::ImportData { .. }
        | Edit::AddLink { .. }
        | Edit::SetLink { .. }
        | Edit::DeleteLink { .. }
        | Edit::RemoveLinks { .. }
        | Edit::AddLinks { .. }
        | Edit::Sanitize
        | Edit::XfaToStatic
        | Edit::SetFieldProps { .. }
        | Edit::DeleteField { .. }
        | Edit::DeleteWidget { .. }
        | Edit::DuplicateField { .. }
        | Edit::CopyField { .. }
        | Edit::PasteField { .. }
        | Edit::SetTabOrder { .. }
        | Edit::MoveInTabOrder { .. }
        | Edit::SetCalculationOrder { .. }
        | Edit::SetInitialView(_)
        | Edit::FixHairlines { .. }
        | Edit::RenameInk { .. }
        | Edit::AddAttachment { .. }
        | Edit::DeleteAttachment { .. }
        | Edit::ConvertColours { .. }
        | Edit::ConvertSpotsToProcess { .. }
        | Edit::EditAttachmentDescription { .. }
        | Edit::AutoTagText
        | Edit::SetAltText { .. }
        | Edit::AutoTagFormFields
        | Edit::SetTagProperty { .. }
        | Edit::MoveTag { .. }
        | Edit::MarkDecorative { .. }
        | Edit::MarkTagArtifact { .. }
        | Edit::MarkUntaggedArtifact { .. }
        | Edit::LayoutTableToBlocks { .. }
        | Edit::AddOcrText { .. }
        | Edit::EnhanceScan { .. }
        | Edit::SetDocumentScript { .. }
        | Edit::SetFieldScript { .. }
        | Edit::RemoveStandardId { .. }
        | Edit::EditTextLine { .. }
        | Edit::FramedText(_) | Edit::EditTextBlock { .. }
        | Edit::PrepareText { .. }
        | Edit::RegisterTextFont { .. }
        | Edit::EditPageImage { .. }
        | Edit::MoveVectorArtwork { .. }
        | Edit::DeleteVectorArtwork { .. }
        | Edit::LockContent { .. }
        | Edit::Flatten { .. }
        | Edit::FlattenFillSign => {
            if p.modify() {
                Ok(())
            } else {
                Err(EditError::NotPermitted("changes to the document"))
            }
        }
        Edit::Batch { edits, .. } => edits.iter().try_for_each(|e| check_permission(e, p)),
    }
}

/// What a comment import left out of comments it did import (an appearance it could not read),
/// in the repair log as one line: said, not slipped in. The first five are named, each in at
/// most [`SKIPPED_CHARS`] characters with control characters escaped (a name from the file
/// holding a line break would otherwise read as a repair of its own).
fn note_skipped(doc: &mut craft_pdf::cos::Document, report: &baya_pdf_xfdf::Report) {
    if report.skipped.is_empty() {
        return;
    }
    let shown: Vec<String> = report.skipped.iter().take(5).map(|s| skipped_text(s)).collect();
    let more = report.skipped.len().saturating_sub(shown.len());
    let more = if more > 0 { format!("; and {more} more") } else { String::new() };
    doc.note_repair(format!(
        "imported {} comment{} without the appearance the file gave {} (Baya PDF draws it where it can; it may look different or not show): {}{more}",
        report.skipped.len(),
        if report.skipped.len() == 1 { "" } else { "s" },
        if report.skipped.len() == 1 { "it" } else { "them" },
        shown.join("; ")
    ));
}

/// The comments whose actions an import did not carry in (an action can run code or open a file),
/// in the repair log as one line of their own: the comments themselves were imported.
fn note_actions_dropped(doc: &mut craft_pdf::cos::Document, report: &baya_pdf_xfdf::Report) {
    let count = report.actions_dropped.len();
    if count == 0 {
        return;
    }
    let shown: Vec<String> = report.actions_dropped.iter().take(5).map(|s| skipped_text(s)).collect();
    let more = if count > shown.len() { format!("; and {} more", count - shown.len()) } else { String::new() };
    doc.note_repair(format!(
        "didn't import the actions of {count} comment{} (an action can run code or open a file): {}{more}",
        if count == 1 { "" } else { "s" },
        shown.join("; ")
    ));
}

/// Up to the first five of `names`, quoted and joined, then how many more there are.
fn listed_names(names: &[String]) -> String {
    let shown: Vec<String> = names.iter().take(5).map(|n| format!("\"{}\"", skipped_text(n))).collect();
    match names.len().saturating_sub(shown.len()) {
        0 => shown.join(", "),
        more => format!("{}; and {more} more", shown.join(", ")),
    }
}

/// What a form-data import took from a file that also gave values the form refused (a value its
/// field can't hold, such as an option it doesn't list): the repair log names the fields, so a
/// partial import is said, not slipped in.
fn note_rejected(doc: &mut craft_pdf::cos::Document, report: &baya_pdf_xfdf::Report) {
    if report.rejected.is_empty() {
        return;
    }
    let count = report.rejected.len();
    doc.note_repair(format!(
        "imported form data without the value{} the form refused for {}",
        if count == 1 { "" } else { "s" },
        listed_names(&report.rejected)
    ));
}

/// At most this many characters of one skipped comment's description in the repair log.
const SKIPPED_CHARS: usize = 200;

/// `s` for one line of the repair log: control characters and line separators escaped, cut to
/// [`SKIPPED_CHARS`] characters.
fn skipped_text(s: &str) -> String {
    let mut out = String::new();
    for (n, c) in s.chars().enumerate() {
        if n == SKIPPED_CHARS {
            out.push('…');
            break;
        }
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// Dates and unique ids stamped onto what an edit creates.
pub(crate) struct EditCtx {
    /// Field scripts run (`None`: JavaScript is off) and what they produced.
    pub(crate) js: Option<js::JsRunner>,
    defer_reset_callbacks: bool,
    /// A laid-out XFA form's template (`None`: not an XFA form, or JavaScript is off) and what
    /// its scripts produced.
    pub(crate) xfa: Option<Arc<baya_pdf_xfa::model::Template>>,
    pub(crate) xfa_out: js::JsOutput,
    /// The datasets stream this edit wrote (later writes in the edit replace it in place).
    pub(crate) xfa_datasets: Option<craft_pdf::cos::ObjRef>,
    /// A form script ran too long and was abandoned: the document's scripts go off.
    pub(crate) xfa_ran_away: bool,
    /// An XFA enter or exit event whose scripts changed nothing: no edit to keep.
    pub(crate) xfa_unchanged: bool,
    /// What the XFA scripts' time limits are multiplied by ([`Session::with_xfa_time_scale`]).
    pub(crate) xfa_time_scale: u32,
    /// The answers the edit's XFA event takes ([`Session::xfa_answers`](crate::Session)).
    pub(crate) xfa_answers: xfa::XfaAnswers,
    /// The form's scripts or new data laid it out again: its pages and widgets were replaced.
    pub(crate) xfa_relaid: bool,
    /// The edit took the XFA out of the form: what went with it, for the document's warnings.
    pub(crate) xfa_removed: Vec<String>,
    /// Pages in the document, for `xfa.layout.pageCount()`.
    pub(crate) pages: usize,
    /// Whether the viewer highlights form fields, for `app.runtimeHighlight`.
    pub(crate) highlight: bool,
    pub(crate) date: Option<String>,
    /// Today in local time, for date tokens.
    pub(crate) today: (i64, u32, u32),
    pub(crate) seed: u64,
    pub(crate) count: u64,
    /// Platform CSPRNG (`getrandom::fill`). Tests replace it so Protect can fail closed.
    pub(crate) rng: fn(&mut [u8]) -> Result<(), getrandom::Error>,
    /// Fields the edit renamed to keep imported names separate (old → new), for the repair
    /// log and the undo label.
    pub(crate) renamed_fields: Vec<(String, String)>,
    /// The overlay streams the edit's applied redactions added, which alone the renderer's check
    /// leaves out.
    pub(crate) redaction_overlays: Vec<craft_pdf::cos::ObjRef>,
    /// The marks the edit's applied redactions took out (a batch's included), as they were when
    /// each apply ran, for the renderer's check.
    /// Each applied mark with the page object it was drawn on, which a later page move changes the
    /// index of but not the identity.
    pub(crate) redaction_marks: Vec<(craft_pdf::cos::ObjRef, baya_pdf_redact::Mark)>,
    /// What the edit's applied redactions left as it was that still holds the removed text.
    pub(crate) redaction_elsewhere: Option<baya_pdf_redact::Elsewhere>,
    /// What became of the PDF/A and PDF/UA identification when the edit's applied redactions
    /// removed the catalog's XMP packet.
    pub(crate) redaction_identification: baya_pdf_redact::Identification,
    /// What [`Edit::PrepareText`] prepared, repaired and left grouped, for
    /// [`Session::prepare_text`](crate::Session::prepare_text).
    pub(crate) prepared: Option<baya_pdf_edit::text::forms::Preparation>,
}

impl EditCtx {
    /// The field highlight (`app.runtimeHighlight`) the edit's next script reads: the field
    /// scripts' runner holds it while there is one (its scripts change it there), else the edit.
    pub(crate) fn highlight(&self) -> bool {
        self.js.as_ref().map_or(self.highlight, |js| js.doc.runtime_highlight)
    }

    /// A script changed the field highlight: both script runtimes of the edit read the new one,
    /// so a later edit of a batch sees it whichever kind of script it runs.
    pub(crate) fn set_highlight(&mut self, on: bool) {
        self.highlight = on;
        if let Some(js) = self.js.as_mut() {
            js.doc.runtime_highlight = on;
        }
    }

    /// The context for one edit: `now` (the session's clock) dates it, and with `salt` seeds the
    /// ids it makes.
    pub(crate) fn new(now: Option<i64>, salt: u64) -> Self {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64 ^ salt;
        if let Some(t) = now {
            seed ^= (t as u64).rotate_left(17);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if now.is_some() {
            // Real clock: mix in sub-second time so ids from two sessions don't collide.
            seed ^= std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as u64).unwrap_or(0) << 32;
        }
        Self {
            js: None,
            defer_reset_callbacks: false,
            xfa: None,
            xfa_out: Default::default(),
            xfa_datasets: None,
            xfa_ran_away: false,
            xfa_unchanged: false,
            xfa_time_scale: 1,
            xfa_answers: Default::default(),
            xfa_relaid: false,
            xfa_removed: Vec::new(),
            pages: 0,
            highlight: false,
            date: now.map(craft_pdf::cos::pdf_date),
            today: (1970, 1, 1),
            seed,
            count: 0,
            rng: getrandom::fill,
            renamed_fields: Vec::new(),
            redaction_overlays: Vec::new(),
            redaction_marks: Vec::new(),
            redaction_elsewhere: None,
            redaction_identification: baya_pdf_redact::Identification::default(),
            prepared: None,
        }
    }

    /// 32 bytes of entropy for new encryption keys, salts and generated owner passwords from the
    /// platform CSPRNG. Fails closed when secure randomness is unavailable.
    fn entropy(&mut self) -> Result<[u8; 32], EditError> {
        let mut out = [0u8; 32];
        (self.rng)(&mut out).map_err(|e| EditError::Protection(format!("no secure randomness available: {e}")))?;
        if out == [0u8; 32] {
            return Err(EditError::Protection("no secure randomness available".into()));
        }
        Ok(out)
    }

    /// A fresh `/NM`: a random-looking UUID (version 4 layout) from a splitmix64 stream.
    pub(crate) fn meta(&mut self) -> baya_pdf_annot::Meta {
        let mut next = || {
            self.count += 1;
            let mut z = self.seed.wrapping_add(self.count.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        let (a, b) = (next(), next());
        let id = format!(
            "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
            a >> 32,
            (a >> 16) & 0xffff,
            a & 0xfff,
            0x8000 | (b >> 48) & 0x3fff,
            b & 0xffff_ffff_ffff
        );
        baya_pdf_annot::Meta { date: self.date.clone(), id }
    }
}

fn run_edit_page_image(doc: &mut craft_pdf::cos::Document, page: usize, index: usize, change: &ImageEdit) -> Result<(), EditError> {
    match change {
        ImageEdit::Move(to) if !to.iter().all(|v| v.is_finite()) => {
            return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("invalid position".into())));
        }
        ImageEdit::Transform(t) => {
            let [a, b, c, d, _, _] = *t;
            let determinant = a * d - b * c;
            if !t.iter().all(|v| v.is_finite()) || !determinant.is_finite() || determinant.abs() < 1e-9 {
                return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("the image transform must be finite and nonsingular".into())));
            }
        }
        ImageEdit::Crop(keep) if !keep.iter().all(|v| v.is_finite()) => {
            return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("invalid crop".into())));
        }
        _ => {}
    }
    let img = baya_pdf_edit::page_images(doc, page)?
        .into_iter()
        .nth(index)
        .ok_or_else(|| EditError::Edit(baya_pdf_edit::EditError::Invalid(format!("page {} has no image {}", page + 1, index + 1))))?;
    let c = match change {
        ImageEdit::Move(to) => baya_pdf_edit::ImageChange::Transform(baya_pdf_edit::rect_to_rect(img.rect, *to)),
        ImageEdit::Transform(t) => baya_pdf_edit::ImageChange::Transform(*t),
        ImageEdit::Rotate(q) => {
            baya_pdf_edit::ImageChange::Transform(baya_pdf_edit::turn_about_centre(img.visible_rect.unwrap_or(img.rect), *q, false, false))
        }
        ImageEdit::RotateBy(degrees) => {
            let t = baya_pdf_edit::turn_by_degrees(img.visible_rect.unwrap_or(img.rect), *degrees)
                .ok_or_else(|| EditError::Edit(baya_pdf_edit::EditError::Invalid("the rotation angle must be a finite number".into())))?;
            baya_pdf_edit::ImageChange::Transform(t)
        }
        ImageEdit::Flip { horizontal } => baya_pdf_edit::ImageChange::Transform(baya_pdf_edit::turn_about_centre(
            img.visible_rect.unwrap_or(img.rect),
            0,
            *horizontal,
            !*horizontal,
        )),
        ImageEdit::Replace { name, bytes } => {
            if img.is_form {
                return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("grouped Form artwork cannot be replaced with a bitmap".into())));
            }
            baya_pdf_edit::ImageChange::Replace(embed_image(doc, name, bytes)?.0)
        }
        ImageEdit::Crop(keep) => baya_pdf_edit::ImageChange::Crop(*keep),
        ImageEdit::Delete => baya_pdf_edit::ImageChange::Delete,
        ImageEdit::Arrange(order) => baya_pdf_edit::ImageChange::Arrange(*order),
        ImageEdit::RemoveCrop => baya_pdf_edit::ImageChange::RemoveCrop,
        ImageEdit::Ungroup => baya_pdf_edit::ImageChange::Ungroup,
        ImageEdit::Opacity(alpha) => baya_pdf_edit::ImageChange::Opacity(*alpha),
    };
    let page_model = baya_pdf_model::pages(doc)
        .into_iter()
        .nth(page)
        .ok_or_else(|| EditError::Edit(baya_pdf_edit::EditError::Invalid(format!("page {} not found", page + 1))))?;
    let image_stream_ref = |doc: &craft_pdf::cos::Document, page: &craft_pdf::cos::Dict| {
        let contents = page.get(b"Contents")?;
        match &*doc.resolve(contents) {
            craft_pdf::cos::Object::Array(a) => a.get(img.stream).and_then(|o| o.as_ref()),
            _ if img.stream == 0 => contents.as_ref(),
            _ => None,
        }
    };
    let target_stream_obj = image_stream_ref(doc, &page_model.dict);

    let added_items: Vec<(usize, baya_pdf_edit::Added)> = baya_pdf_edit::list_added(doc).into_iter().filter(|a| a.page == page).enumerate().collect();
    // Ownership belongs to the drawing stream, not the XObject: original and added images may
    // show the same resource without sharing an editable item.
    let shows_image = |a: &baya_pdf_edit::Added| img.object.is_some_and(|t| matches!(&a.content, AddedContent::Image(ai) if ai.image == t));
    let matched_added = added_items.iter().find(|(_, a)| target_stream_obj == Some(a.obj) && (img.object.is_none() || shows_image(a)));

    let mut ai_to_update = None;
    if let Some((added_idx, added_item)) = matched_added
        && let AddedContent::Image(ai) = added_item.content.clone()
    {
        // Page visibility alone is not a crop: dragging an added image over the page edge
        // must not discard its editable added-item identity on the next resize.
        let has_active_crop = ai.crop.iter().any(|v| v.abs() > 1e-6)
            || img.frame_rect().is_none_or(|frame| frame.iter().zip(img.rect).any(|(a, b)| (a - b).abs() > 1e-4));
        let non_axis_transform = matches!(change, ImageEdit::Transform([a, b, c, d, _, _])
            if !((b.abs() < 1e-5 && c.abs() < 1e-5) || (a.abs() < 1e-5 && d.abs() < 1e-5)));
        let deleting = matches!(change, ImageEdit::Delete);
        let should_promote = deleting
            || has_active_crop
            || non_axis_transform
            || matches!(change, ImageEdit::Crop(_) | ImageEdit::RemoveCrop | ImageEdit::RotateBy(_) | ImageEdit::Arrange(_) | ImageEdit::Opacity(_));

        if should_promote {
            let marked_stream = if deleting {
                // Delete first so the rewrite isolates the selected occurrence of a shared stream.
                baya_pdf_edit::change_image(doc, page, index, &c)?;
                doc.get(page_model.obj)
                    .as_dict()
                    .and_then(|dict| image_stream_ref(doc, dict))
                    .filter(|&reference| reference != added_item.obj)
                    .ok_or_else(|| baya_pdf_edit::EditError::Invalid("the rewritten image content stream is unavailable".into()))?
            } else {
                added_item.obj
            };
            doc.update_dict(marked_stream, |d| {
                d.remove(b"PCAdded");
                d.remove(b"PCMark");
            })
            .map_err(|e| EditError::Edit(baya_pdf_edit::EditError::Invalid(e.to_string())))?;
            if deleting {
                return Ok(());
            }
        } else {
            ai_to_update = Some((*added_idx, ai));
        }
    }

    if let Some((added_idx, mut ai)) = ai_to_update {
        let view = Matrix(page_model.view_matrix(doc));
        let to_display = view.invert().ok_or_else(|| EditError::Edit(baya_pdf_edit::EditError::Invalid("invalid page transform".into())))?;

        match change {
            ImageEdit::Move(to) => {
                ai.rect = to_display.bbox(*to);
                baya_pdf_edit::update_content(doc, page, added_idx, &AddedContent::Image(ai))?;
            }
            ImageEdit::Transform(_) | ImageEdit::Flip { .. } => {
                let baya_pdf_edit::ImageChange::Transform(t) = c else {
                    return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("expected transform".into())));
                };
                let t_display = view.then(&Matrix(t)).then(&to_display);
                let [ta, tb, tc, td, _, _] = t_display.0;
                let is_parallel = tb.abs() < 1e-5 && tc.abs() < 1e-5;
                let is_perpendicular = ta.abs() < 1e-5 && td.abs() < 1e-5;

                let (quarters_ccw, disp_flip_h, disp_flip_v) = if is_parallel {
                    (0, ta < 0.0, td < 0.0)
                } else if is_perpendicular {
                    match (tb > 0.0, tc > 0.0) {
                        (true, false) => (1, false, false),
                        (false, true) => (3, false, false),
                        (true, true) => (1, false, true),
                        (false, false) => (1, true, false),
                    }
                } else {
                    return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid(
                        "non-axis-aligned transforms are not supported for added images".into(),
                    )));
                };
                let (toggle_h, toggle_v) = if ai.rotation % 2 == 1 { (disp_flip_v, disp_flip_h) } else { (disp_flip_h, disp_flip_v) };
                ai.flip_h ^= toggle_h;
                ai.flip_v ^= toggle_v;
                ai.rotation = (ai.rotation + quarters_ccw) % 4;
                ai.rect = t_display.bbox(ai.rect);
                baya_pdf_edit::update_content(doc, page, added_idx, &AddedContent::Image(ai))?;
            }
            ImageEdit::Rotate(q) => {
                let k = ((4 - q.rem_euclid(4)) % 4) as u8;
                ai.rotation = (ai.rotation + k) % 4;
                let r = ai.rect;
                let (cx, cy) = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
                if k % 2 == 1 {
                    let (w, h) = (r[2] - r[0], r[3] - r[1]);
                    ai.rect = [cx - h / 2.0, cy - w / 2.0, cx + h / 2.0, cy + w / 2.0];
                }
                baya_pdf_edit::update_content(doc, page, added_idx, &AddedContent::Image(ai))?;
            }
            ImageEdit::Replace { .. } => {
                let baya_pdf_edit::ImageChange::Replace(new_image) = c else {
                    return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("expected replace".into())));
                };
                ai.image = new_image;
                baya_pdf_edit::update_content(doc, page, added_idx, &AddedContent::Image(ai))?;
            }
            ImageEdit::Crop(_)
            | ImageEdit::RemoveCrop
            | ImageEdit::RotateBy(_)
            | ImageEdit::Arrange(_)
            | ImageEdit::Delete
            | ImageEdit::Ungroup
            | ImageEdit::Opacity(_) => {
                baya_pdf_edit::change_image(doc, page, index, &c)?;
            }
        }
    } else {
        baya_pdf_edit::change_image(doc, page, index, &c)?;
    }
    Ok(())
}

/// Forget cached calculation order and field metadata after changing the form structure.
fn invalidate_form_script_snapshot(cx: &mut EditCtx) {
    if let Some(js) = cx.js.as_mut() {
        js.invalidate_calculations();
        js.invalidate_field_snapshots();
    }
}

/// Perform an edit on a working copy (the caller discards it on error).
pub(crate) fn run_edit(doc: &mut craft_pdf::cos::Document, edit: &Edit, cx: &mut EditCtx) -> Result<(), EditError> {
    crate::content_lock::check(doc, edit)?;
    match edit {
        Edit::LockContent { page, target, locked } => crate::content_lock::set(doc, *page, *target, *locked)?,
        Edit::RotatePages { pages, degrees } => baya_pdf_organize::rotate_pages(doc, pages, *degrees)?,
        Edit::DeletePages { pages } => baya_pdf_organize::delete_pages(doc, pages)?,
        Edit::MovePages { pages, to } => baya_pdf_organize::move_pages(doc, pages, *to)?,
        Edit::ReversePages { pages } => baya_pdf_organize::reverse_pages(doc, pages)?,
        Edit::InsertBlankPage { at, width, height } => {
            baya_pdf_organize::insert_blank_page(doc, *at, *width, *height)?;
        }
        Edit::SetInfo { key, value } => baya_pdf_organize::set_info(doc, key, value)?,
        Edit::DuplicatePages { pages, at } | Edit::DuplicatePagesIndependent { pages, at } => {
            pages::duplicate_pages(doc, cx, matches!(edit, Edit::DuplicatePagesIndependent { .. }), pages, *at)?
        }
        Edit::SpawnTemplate { name, at, rename } => {
            baya_pdf_organize::spawn_template(doc, name, *at, *rename)?;
        }
        Edit::SetTemplateHidden { name, hidden } => baya_pdf_organize::set_template_hidden(doc, name, *hidden)?,
        Edit::ReplacePages { pages, name, bytes, src_pages } => {
            let src = crate::sources::open_source_into(name, bytes, doc)?;
            baya_pdf_organize::replace_pages(doc, pages, &src, src_pages)?;
        }
        Edit::SetPageBox { pages, which, spec } => baya_pdf_organize::set_page_box(doc, pages, *which, *spec)?,
        Edit::SetTransition { pages, spec } => baya_pdf_organize::set_transition(doc, pages, spec)?,
        Edit::InsertPagesFrom { name, bytes, pages, at, field_conflicts } => {
            pages::insert_pages_from(doc, cx, name, bytes, pages, *at, *field_conflicts)?
        }
        Edit::AddBookmark { parent, index, title, page, left, top } => {
            baya_pdf_organize::add_bookmark_at(doc, parent, *index, title, *page, *left, *top)?;
        }
        Edit::RenameBookmark { path, title } => baya_pdf_organize::rename_bookmark(doc, path, title)?,
        Edit::DeleteBookmark { path } => baya_pdf_organize::delete_bookmark(doc, path)?,
        Edit::MoveBookmark { from, to_parent, index } => {
            baya_pdf_organize::move_bookmark(doc, from, to_parent, *index)?;
        }
        Edit::SetBookmarkPage { path, page } => baya_pdf_organize::set_bookmark_page(doc, path, *page)?,
        Edit::SetBookmarkColor { path, color } => baya_pdf_organize::set_bookmark_color(doc, path, *color)?,
        Edit::SetBookmarkStyle { path, bold, italic } => baya_pdf_organize::set_bookmark_style(doc, path, *bold, *italic)?,
        Edit::ImportBookmarks { parent, index, bookmarks, replace } => {
            baya_pdf_organize::import_outline(doc, parent, *index, bookmarks, *replace)?;
        }
        Edit::BookmarksFromStructure => {
            baya_pdf_organize::add_bookmark_tree(doc, "Untitled", &crate::suggest_outline::structure_entries(doc).0)?;
        }
        Edit::BookmarksFromTextStyles { levels } => pages::bookmarks_from_text_styles(doc, levels)?,
        Edit::NumberPages { from, to, style, prefix, first } => baya_pdf_organize::number_pages(doc, *from, *to, *style, prefix, *first)?,
        Edit::AddMeasurement(m) => {
            measure::add(doc, m, &cx.meta())?;
        }
        Edit::SetMeasurementScale { page, bbox, name, scale } => measure::set_scale(doc, *page, *bbox, name, scale)?,
        Edit::MeasurementGroup(g) => {
            measure::groups::apply(doc, g, &cx.meta())?;
        }
        Edit::AddAnnotation(a) | Edit::AddPrintableNote(a) => {
            crate::comments::add_annotation(doc, a, &cx.meta(), matches!(edit, Edit::AddPrintableNote(_)))?;
        }
        Edit::AddRoundedRectangle { annotation, radius, squircle } => {
            crate::comments::rectangle::add(doc, annotation, *radius, *squircle, &cx.meta())?
        }
        Edit::PasteComments { xfdf, page, offset } => annotations::paste_comments(doc, cx, xfdf, *page, *offset)?,
        Edit::AddCustomStamp { page, rect, name, file, author, line } => {
            annotations::add_custom_stamp(doc, cx, (*page, *rect), name, file, author, line)?
        }
        Edit::AddModel3d { page, rect, model, poster, activation, name } => {
            annotations::add_model3d(doc, cx, (*page, *rect), model, poster, activation, name)?
        }
        Edit::DeleteAnnotation { page, index } => baya_pdf_annot::delete_annotation(doc, *page, *index)?,
        Edit::SetAnnotationContents { page, index, text } => baya_pdf_annot::set_contents(doc, *page, *index, text, &cx.meta())?,
        Edit::ReplyToAnnotation { page, index, text, author } => {
            baya_pdf_annot::add_reply(doc, *page, *index, text, author, &cx.meta())?;
        }
        Edit::SetAnnotationStatus { page, index, state, author } => {
            baya_pdf_annot::set_review_state(doc, *page, *index, *state, author, &cx.meta())?;
        }
        Edit::EraseInk { page, index, path, radius } => {
            baya_pdf_annot::erase_ink(doc, *page, *index, path, *radius, &cx.meta())?;
        }
        Edit::FixHairlines { pages, settings } => content::fix_hairlines(doc, pages, settings)?,
        Edit::RenameInk { from, to } => content::rename_ink(doc, from, to)?,
        Edit::AddAttachment { name, bytes, description, mime } => {
            baya_pdf_organize::add_attachment(doc, name, bytes, description.as_deref(), mime.as_deref(), cx.date.as_deref())?;
        }
        Edit::DeleteAttachment { key } => baya_pdf_organize::delete_attachment(doc, key)?,
        Edit::ConvertColours { pages, settings } => content::convert_colours(doc, pages, settings)?,
        Edit::ConvertSpotsToProcess { inks } => content::convert_spots_to_process(doc, inks)?,
        Edit::EditAttachmentDescription { key, description } => {
            baya_pdf_organize::set_attachment_description(doc, key, description.as_deref())?;
        }
        Edit::ReplaceText { page, quads, text, author, strike, caret } => {
            annotations::replace_text(doc, cx, *page, quads, text, author, (strike, caret))?
        }
        Edit::MarkAnnotation { page, index, marked, author } => {
            baya_pdf_annot::set_marked(doc, *page, *index, *marked, author, &cx.meta())?;
        }
        Edit::LockAnnotation { page, index, locked } => baya_pdf_annot::set_locked(doc, *page, *index, *locked)?,
        Edit::SetNotePrintable { page, index, printable } => crate::comments::set_note_printable(doc, *page, *index, *printable)?,
        Edit::MoveAnnotation { page, index, dx, dy } => crate::comments::move_annotation(doc, *page, *index, *dx, *dy, &cx.meta())?,
        Edit::ReshapeAnnotation { page, index, points } => baya_pdf_annot::set_points(doc, *page, *index, points, &cx.meta())?,
        Edit::SetAnnotationPopup { page, index, rect, open } => baya_pdf_annot::set_popup(doc, *page, *index, *rect, *open, &cx.meta())?,
        Edit::SetMarkupRange { page, index, quads } => {
            baya_pdf_annot::set_quads(doc, *page, *index, quads, &cx.meta())?;
            crate::comments::underline::apply(doc, *page, *index, None)?;
        }
        Edit::TransformNote { page, index, rect, angle, aspect } => {
            crate::comments::transform_note(doc, *page, *index, *rect, *angle, *aspect, &cx.meta())?
        }
        Edit::ResizeAnnotation { page, index, rect } => crate::comments::resize_annotation(doc, *page, *index, *rect, &cx.meta())?,
        Edit::TransformRectangle { page, index, rect, angle, aspect } => {
            crate::comments::rectangle::transform(doc, *page, *index, *rect, *angle, *aspect, &cx.meta())?
        }
        Edit::TransformInk { page, index, rect, angle, aspect, strokes } => {
            crate::comments::ink::transform(doc, *page, *index, *rect, [*angle, *aspect], strokes, &cx.meta())?
        }
        Edit::SetRectangleRadius { page, index, radius, squircle } => {
            crate::comments::rectangle::set(doc, *page, *index, *radius, *squircle, &cx.meta())?
        }
        Edit::StyleAnnotation { page, index, color, opacity, width, endings } => {
            annotations::style_annotation(doc, cx, (*page, *index), *color, *opacity, *width, endings)?
        }
        Edit::FillAnnotation { page, index, fill } => crate::comments::set_fill(doc, *page, *index, *fill, &cx.meta())?,
        Edit::PartOpacity { page, index, fill, text } => {
            baya_pdf_annot::set_part_opacity(doc, *page, *index, *fill, *text, &cx.meta())?;
            crate::comments::underline::apply(doc, *page, *index, None)?;
            crate::comments::rectangle::apply(doc, *page, *index)?;
        }
        Edit::FontSizeAnnotation { page, index, size } => baya_pdf_annot::set_font_size(doc, *page, *index, *size, &cx.meta())?,
        Edit::BorderColorAnnotation { page, index, color } => baya_pdf_annot::set_border_color(doc, *page, *index, *color, &cx.meta())?,
        Edit::BorderShapeAnnotation { page, index, shape } => baya_pdf_annot::set_border_shape(doc, *page, *index, *shape, &cx.meta())?,
        Edit::SetAnnotationInfo { page, index, author, subject, icon } => {
            annotations::set_annotation_info(doc, cx, *page, *index, author, subject, *icon)?
        }
        Edit::SetFieldValue { name, value } => forms::set_field_value(doc, cx, name, value)?,
        Edit::ApplyScriptChanges { changes } => forms::apply_script_changes(doc, cx, changes)?,
        Edit::XfaEvent { som, activity } => forms::xfa_event(doc, cx, som, activity)?,
        Edit::SetFieldImage { name, image } | Edit::SetFieldImageTarget { name, image, .. } => forms::set_field_image(doc, cx, edit, name, image)?,
        Edit::ResetForm { names } => forms::reset_form(doc, cx, names)?,
        Edit::AddField { page, rect, kind, name } => {
            baya_pdf_forms::add_field(doc, *page, *rect, kind, name.as_deref())?;
            invalidate_form_script_snapshot(cx);
        }
        Edit::SetFieldProps { name, props } => {
            baya_pdf_forms::set_props(doc, name, props)?;
            invalidate_form_script_snapshot(cx);
        }
        Edit::DuplicateField { name, pages } => forms::duplicate_field(doc, cx, name, pages)?,
        Edit::PasteField { name, widgets, page, offset } => {
            baya_pdf_forms::paste_field(doc, name, widgets, *page, *offset)?;
        }
        Edit::DeleteField { name } => {
            baya_pdf_forms::delete_field(doc, name)?;
            invalidate_form_script_snapshot(cx);
        }
        Edit::DeleteWidget { name, widget } => {
            baya_pdf_forms::delete_widget(doc, name, *widget)?;
            invalidate_form_script_snapshot(cx);
        }
        Edit::CopyField { source, widget, page, rect, name } => {
            baya_pdf_forms::copy_field(doc, source, *widget, *page, *rect, name)?;
            invalidate_form_script_snapshot(cx);
        }
        Edit::SetTabOrder { pages, order } => baya_pdf_forms::set_tab_order(doc, pages, *order)?,
        Edit::MoveInTabOrder { name, earlier } => baya_pdf_forms::move_in_tab_order(doc, name, *earlier)?,
        // As after a script edit: the values the new order gives show at once.
        Edit::SetCalculationOrder { names } => forms::set_calculation_order(doc, cx, names)?,
        Edit::SetInitialView(v) => baya_pdf_organize::set_initial_view(doc, v)?,
        Edit::AutoTagText => {
            a11y::autotag_text(doc).map_err(|e| EditError::Accessibility(e.to_string()))?;
        }
        Edit::SetAltText { figure, alt } => {
            let r = craft_pdf::cos::ObjRef::new(*figure, doc.generation(*figure));
            a11y::set_alt(doc, r, alt.as_deref()).map_err(|e| EditError::Accessibility(e.to_string()))?;
        }
        Edit::AutoTagFormFields => {
            a11y::tag_form_fields(doc).map_err(EditError::Accessibility)?;
        }
        Edit::SetTagProperty { object, property, value } => {
            a11y::set_tag_property(doc, *object, *property, value.as_deref()).map_err(|e| EditError::Accessibility(e.to_string()))?;
        }
        Edit::MoveTag { object, anchor, placement } => {
            a11y::move_tag(doc, *object, *anchor, *placement).map_err(|e| EditError::Accessibility(e.to_string()))?;
        }
        Edit::EditTextLine { page, line, text } => {
            baya_pdf_edit::replace_line(doc, *page, *line, text)?;
        }
        Edit::SetFieldScript { name, event, script } => forms::set_field_script(doc, cx, name, event, script)?,
        Edit::ConvertPdfA { level } => {
            baya_pdf_preflight::convert(doc, *level).map_err(|e| EditError::Invalid(e.to_string()))?;
        }
        Edit::RemoveStandardId { standard } => baya_pdf_organize::remove_standard_id(doc, *standard)?,
        Edit::SetDocumentScript { name, script } => baya_pdf_forms::set_document_script(doc, name, script.as_deref())?,
        Edit::AddOcrText { page, words } => {
            crate::ocr::layer::add_text(doc, *page, words)?;
        }
        Edit::EnhanceScan { images } => crate::scan_clean::write_back(doc, images)?,
        Edit::EditPageImage { page, index, change } => run_edit_page_image(doc, *page, *index, change)?,
        Edit::MoveVectorArtwork { page, index, rect } => crate::artwork::move_artwork(doc, *page, *index, *rect)?,
        Edit::DeleteVectorArtwork { page, index } => crate::artwork::delete_artwork(doc, *page, *index)?,
        Edit::DeleteComponents { page, targets } => delete_components(doc, *page, targets, cx)?,
        Edit::MoveComponents { page, targets, offset } => move_components(doc, *page, targets, *offset, cx)?,
        Edit::MoveObjects { page, objects, offset } => baya_pdf_edit::move_objects(doc, *page, objects, *offset)?,
        Edit::DeleteObjects { page, objects } => crate::object_clip::delete(doc, *page, objects, |doc, edit| run_edit(doc, edit, cx))?,
        Edit::PasteObjects { page, clip, offset } => crate::object_clip::paste(doc, *page, clip, *offset)?,
        Edit::FramedText(framed) => framed.apply(doc, |doc, edit| run_edit(doc, edit, cx))?,
        Edit::EditTextBlock { page, block, text, style } => {
            added_text::rewrite(doc, *page, *block, text, style)?;
        }
        Edit::PrepareText { page } => content::prepare_text(doc, cx, *page)?,
        Edit::RegisterTextFont { page, bytes } => {
            baya_pdf_edit::text::register_text_font(doc, *page, bytes)?;
        }
        Edit::MarkDecorative { figure } => {
            let r = craft_pdf::cos::ObjRef::new(*figure, doc.generation(*figure));
            a11y::mark_decorative(doc, r).map_err(|e| EditError::Accessibility(e.to_string()))?;
        }
        Edit::MarkTagArtifact { object } => {
            a11y::mark_tag_artifact(doc, *object).map_err(|e| EditError::Accessibility(e.to_string()))?;
        }
        Edit::MarkUntaggedArtifact { pages } => {
            a11y::mark_untagged_artifacts(doc, pages).map_err(|e| EditError::Accessibility(e.to_string()))?;
        }
        Edit::LayoutTableToBlocks { object } => {
            a11y::layout_table_to_blocks(doc, *object).map_err(|e| EditError::Accessibility(e.to_string()))?;
        }
        Edit::AddPrinterMarks { pages, settings, replace } => {
            baya_pdf_edit::add_printer_marks(doc, pages, settings, *replace)?;
        }
        Edit::AddHeaderFooter { pages, settings, replace } => {
            let date = cx.today;
            baya_pdf_edit::add_header_footer(doc, pages, settings, *replace, &baya_pdf_edit::Context { date })?;
        }
        Edit::UpdateHeaderFooter { old, pages, settings } => {
            let date = cx.today;
            baya_pdf_edit::update_header_footer(doc, old, pages, settings, &baya_pdf_edit::Context { date })?;
        }
        Edit::AddWatermark { pages, settings, replace, file } => content::add_watermark(doc, pages, settings, *replace, file)?,
        Edit::AddBackground { pages, settings, replace, file } => content::add_background(doc, pages, settings, *replace, file)?,
        Edit::RemoveMarks { kind } => content::remove_marks(doc, *kind)?,
        Edit::RemoveBates => content::remove_bates(doc)?,
        Edit::AddText { page, text } => {
            baya_pdf_edit::add_content(doc, *page, &AddedContent::Text(text.clone()))?;
        }
        Edit::AddImage { page, rect, name, bytes } => content::add_image(doc, *page, *rect, name, bytes)?,
        Edit::SetQrCode { page, index, rect, text, png } => content::set_qr_code(doc, *page, *index, *rect, text, png)?,
        Edit::UpdateContent { page, index, content } => baya_pdf_edit::update_content(doc, *page, *index, content)?,
        Edit::DeleteContent { page, index } => baya_pdf_edit::delete_content(doc, *page, *index)?,
        Edit::ReplaceImage { page, index, name, bytes } => content::replace_image(doc, *page, *index, name, bytes)?,
        Edit::PasteContent { page, content, file } => content::paste_content(doc, *page, content, file)?,
        Edit::ApplyRedactions { pages } => content::apply_redactions(doc, cx, pages)?,
        Edit::ClearRedactions => {
            baya_pdf_redact::clear_marks(doc, None)?;
        }
        Edit::AddLink { page, rect, action, style } => {
            baya_pdf_annot::links::add(doc, *page, *rect, action, style)?;
        }
        Edit::SetLink { page, index, rect, action, style } => baya_pdf_annot::links::set(doc, *page, *index, *rect, action.as_ref(), style.as_ref())?,
        Edit::DeleteLink { page, index } => baya_pdf_annot::links::delete(doc, *page, *index)?,
        Edit::RemoveLinks { pages } => {
            if baya_pdf_annot::links::remove_all(doc, pages.as_deref())? == 0 {
                return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("there are no links to remove".into())));
            }
        }
        Edit::AddLinks { links, style } => {
            if baya_pdf_annot::links::add_many(doc, links, style)? == 0 {
                return Err(EditError::Edit(baya_pdf_edit::EditError::Invalid("no web addresses were found".into())));
            }
        }
        Edit::ImportData { name, bytes } if bytes.starts_with(b"%PDF-") => {
            let src = comment_source(bytes).map_err(|p| EditError::Source(format!("{name}: {p}")))?;
            import_pdf_comments(doc, &src)?;
        }
        Edit::ImportData { name, bytes } => document::import_data(doc, cx, name, bytes)?,
        Edit::RemoveHidden { which } => {
            baya_pdf_redact::sanitize::remove_hidden(doc, which)?;
        }
        Edit::Sanitize => {
            baya_pdf_redact::sanitize::sanitize(doc)?;
        }
        Edit::Flatten { comments, fields } => document::flatten(doc, cx, *comments, *fields)?,
        Edit::XfaToStatic => document::xfa_to_static(doc, cx)?,
        Edit::FlattenFillSign => {
            let n = baya_pdf_model::pages(doc).len();
            baya_pdf_edit::flatten_fill_sign(doc, &(0..n).collect::<Vec<_>>())?;
        }
        Edit::Protect(p) => document::protect(doc, cx, p)?,
        Edit::RemoveProtection => document::remove_protection(doc)?,
        Edit::Batch { edits, .. } => run_batch(doc, edits, cx)?,
    }
    Ok(())
}

fn move_components(
    doc: &mut craft_pdf::cos::Document,
    page: usize,
    targets: &[ComponentTarget],
    offset: [f64; 2],
    cx: &mut EditCtx,
) -> Result<(), EditError> {
    if targets.is_empty() || targets.len() > baya_pdf_edit::MAX_MOVE_OBJECTS || offset == [0.; 2] || !offset.iter().all(|n| n.abs() <= 1e9) {
        return Err(EditError::Invalid("The selection or move distance is invalid.".into()));
    }
    let mut targets = targets.to_vec();
    targets.sort_unstable();
    targets.dedup();
    let (mut annotations, mut text, mut images, mut vectors) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for target in targets {
        match target {
            ComponentTarget::Annotation(index) => annotations.push(index),
            ComponentTarget::Text(index) => text.push(index),
            ComponentTarget::Image(index) => images.push(index),
            ComponentTarget::Vector(index) => vectors.push(index),
        }
    }
    crate::text_frame::move_frames(doc, page, &text, offset)?;
    baya_pdf_edit::objects::move_canvas_content(doc, page, &text, &images, offset)?;
    crate::artwork::translate_artwork(doc, page, &vectors, offset)?;
    for index in annotations {
        let [dx, dy] = offset;
        crate::comments::move_annotation(doc, page, index, dx, dy, &cx.meta())?;
    }
    Ok(())
}

fn delete_components(doc: &mut craft_pdf::cos::Document, page: usize, targets: &[ComponentTarget], cx: &mut EditCtx) -> Result<(), EditError> {
    let mut targets = targets.to_vec();
    targets.sort_unstable();
    targets.dedup();
    let mut annotations = Vec::new();
    let mut text = Vec::new();
    let blocks =
        if targets.iter().any(|target| matches!(target, ComponentTarget::Text(_))) { baya_pdf_edit::text_blocks(doc, page)? } else { Vec::new() };
    let text_edit = |block| Edit::EditTextBlock { page, block, text: String::new(), style: Default::default() };
    for &target in &targets {
        match target {
            ComponentTarget::Annotation(index) => annotations.push(index),
            ComponentTarget::Text(index) => {
                let block =
                    blocks.get(index).ok_or_else(|| EditError::Invalid("Select the text again. The previous selection is unavailable.".into()))?;
                crate::content_lock::check(doc, &text_edit(index))?;
                text.push((index, crate::BlockKey::of(block)));
            }
            _ => (),
        }
    }
    // Each inventory renumbers in drawing order. Remove higher slots first, before text rewriting.
    for target in targets.into_iter().rev() {
        let edit = match target {
            ComponentTarget::Vector(index) => Edit::DeleteVectorArtwork { page, index },
            ComponentTarget::Image(index) => Edit::EditPageImage { page, index, change: ImageEdit::Delete },
            _ => continue,
        };
        run_edit(doc, &edit, cx)?;
    }
    for (index, key) in text.into_iter().rev() {
        // Rewriting coincident text can remove several blocks at once.
        if let Some(block) = key.find(&baya_pdf_edit::text_blocks(doc, page)?, index) {
            run_edit(doc, &text_edit(block), cx)?;
        }
    }
    baya_pdf_annot::delete_annotations(doc, page, &annotations)?;
    Ok(())
}

/// Apply an edit batch while keeping reset deferral scoped to adjacent script writeback.
fn run_batch(doc: &mut craft_pdf::cos::Document, edits: &[Edit], cx: &mut EditCtx) -> Result<(), EditError> {
    // A form-script event runs on its own: in a batch, its scripts and those the batch's
    // value edits run afterwards (change, exit) would interleave, an exit running twice.
    if edits.iter().any(|e| matches!(e, Edit::XfaEvent { .. })) {
        return Err(EditError::Invalid("a form script event can't be part of a batch of edits".into()));
    }
    // Only contiguous resets immediately preceding script value writeback can
    // defer callbacks. Other edits may read calculated values during validation.
    let mut script_writeback = vec![false; edits.len()];
    let mut writes_values = false;
    for (index, edit) in edits.iter().enumerate().rev() {
        match edit {
            Edit::ResetForm { .. } => script_writeback[index] = writes_values,
            Edit::ApplyScriptChanges { changes } => writes_values = changes.iter().any(|change| change.value.is_some()),
            _ => writes_values = false,
        }
    }
    let deferred = cx.defer_reset_callbacks;
    for (index, e) in edits.iter().enumerate() {
        cx.defer_reset_callbacks = script_writeback[index];
        let result = run_edit(doc, e, cx);
        cx.defer_reset_callbacks = deferred;
        result?;
        if let Some(js) = cx.js.as_mut() {
            if js.refused.is_some() {
                break;
            }
            js.refresh_after_batch_edit(doc, e);
        }
    }
    Ok(())
}
