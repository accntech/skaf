//! Undo/redo: the editing state of a document, its snapshots and their labels.

use std::sync::Arc;

use crate::{AppearanceCache, Edit, EditError, Shape};

/// Maximum number of changes retained per document.
pub(crate) const MAX_UNDO: usize = 100;

/// Save rebases the object graph on a new byte buffer. A hundred saves must
/// not pin a hundred large PDFs just because undo snapshots share their bases.
pub(crate) const HISTORY_BASE_BUDGET: usize = 256 * 1024 * 1024;

/// The passwords that go with one state of a document (protection can change them).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Keys {
    /// What the renderer and inspector open the working file with (the user password).
    pub(crate) render: Option<String>,
    /// What the editor re-opens a saved file with: the strongest password known (owner if any).
    pub(crate) reopen: Option<String>,
}

/// What an edit can change, and so what the view data must be rebuilt from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    /// Anything: re-inspect the whole document.
    Full,
    /// Page content and annotations change together, with page order and geometry intact.
    Canvas,
    /// Document-information entries; page content and appearances are unchanged.
    Metadata,
    /// Only comments: re-read the comment list from the object graph.
    Comments,
    /// Only form field values (and their widget appearances).
    Form,
    /// Positional annotation indexes (links and paper clips); the full inspection is refreshed, but page-content indexes stay valid.
    Links,
    /// Only page content streams, resources and added content/marks: the page tree,
    /// annotations, form fields, links, outline and fonts are unchanged, so the full
    /// re-inspection is skipped (seconds on very large files).
    Content,
}

/// Edits during which field scripts run.
pub(crate) fn uses_scripts(edit: &Edit) -> bool {
    match edit {
        Edit::SetFieldValue { .. }
        | Edit::ResetForm { .. }
        | Edit::ApplyScriptChanges { .. }
        | Edit::SetFieldScript { .. }
        | Edit::SetCalculationOrder { .. } => true,
        Edit::Batch { edits, .. } => edits.iter().any(uses_scripts),
        _ => false,
    }
}

/// Record the stronger scope in history as well. After the last paper clip is
/// removed the post-edit document alone cannot tell undo to restore its index.
pub(crate) fn document_scope(edit: &Edit, doc: &crate::Document) -> Scope {
    match scope_of(edit) {
        Scope::Comments if doc.info.attachments.iter().any(|a| matches!(a.source, skaf_render::AttachmentSource::Annotation { .. })) => Scope::Links,
        scope => scope,
    }
}

pub(crate) fn scope_of(edit: &Edit) -> Scope {
    match edit {
        Edit::DeleteComponents { targets, .. } | Edit::MoveComponents { targets, .. } => {
            let annotation = |target: &crate::ComponentTarget| matches!(target, crate::ComponentTarget::Annotation(_));
            if targets.iter().all(annotation) {
                Scope::Comments
            } else if targets.iter().any(annotation) {
                Scope::Canvas
            } else {
                Scope::Content
            }
        }
        Edit::SetInfo { .. } | Edit::LockContent { .. } => Scope::Metadata,
        Edit::AddPrinterMarks { .. } => Scope::Full,
        // The Attachments list is read from the whole document.
        Edit::AddAttachment { .. } | Edit::DeleteAttachment { .. } | Edit::EditAttachmentDescription { .. } => Scope::Full,
        // A file attachment also changes the Attachments list.
        Edit::AddAnnotation(a) if matches!(a.shape, Shape::Attachment { .. }) => Scope::Full,
        Edit::PasteComments { .. } => Scope::Links,
        Edit::AddMeasurement(_)
        | Edit::AddAnnotation(_)
        | Edit::AddStyledUnderline { .. }
        | Edit::AddRoundedRectangle { .. }
        | Edit::AddPrintableNote(_)
        | Edit::AddCustomStamp { .. }
        | Edit::AddModel3d { .. }
        | Edit::DeleteAnnotation { .. }
        | Edit::SetAnnotationContents { .. }
        | Edit::ReplyToAnnotation { .. }
        | Edit::SetAnnotationStatus { .. }
        | Edit::MarkAnnotation { .. }
        | Edit::LockAnnotation { .. }
        | Edit::SetNotePrintable { .. }
        | Edit::ReplaceText { .. }
        | Edit::EraseInk { .. }
        | Edit::MoveAnnotation { .. }
        | Edit::ReshapeAnnotation { .. }
        | Edit::SetAnnotationPopup { .. }
        | Edit::SetMarkupRange { .. }
        | Edit::SetUnderlineStyle { .. }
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
        | Edit::SetAnnotationInfo { .. } => Scope::Comments,
        Edit::AddLink { .. } | Edit::SetLink { .. } | Edit::DeleteLink { .. } | Edit::RemoveLinks { .. } | Edit::AddLinks { .. } => Scope::Links,
        Edit::SetFieldValue { .. }
        | Edit::ResetForm { .. }
        | Edit::SetFieldImage { .. }
        | Edit::SetFieldImageTarget { .. }
        | Edit::ApplyScriptChanges { .. } => Scope::Form,
        // Page content, resources and added content/marks only: the page tree, annotations,
        // fields, links and document metadata are untouched (see `refresh_content`).
        Edit::MoveObjects { .. }
        | Edit::DeleteObjects { .. }
        | Edit::EditTextLine { .. }
        | Edit::FramedText(_) | Edit::EditTextBlock { .. }
        | Edit::PrepareText { .. }
        | Edit::EditPageImage { .. }
        | Edit::MoveVectorArtwork { .. }
        | Edit::DeleteVectorArtwork { .. }
        | Edit::EnhanceScan { .. }
        | Edit::AddText { .. }
        | Edit::AddImage { .. }
        | Edit::SetQrCode { .. }
        | Edit::UpdateContent { .. }
        | Edit::DeleteContent { .. }
        | Edit::ReplaceImage { .. }
        | Edit::PasteContent { .. }
        | Edit::PasteObjects { .. }
        | Edit::AddHeaderFooter { .. }
        | Edit::UpdateHeaderFooter { .. }
        | Edit::AddWatermark { .. }
        | Edit::AddBackground { .. }
        | Edit::RemoveMarks { .. }
        | Edit::RemoveBates
        | Edit::ConvertColours { .. }
        | Edit::ConvertSpotsToProcess { .. }
        | Edit::FixHairlines { .. }
        // Recognized text is an invisible text layer stamped on its page, with its font in the
        // page's resources (#6310): a full re-inspection made applying one word cost seconds on
        // a large file.
        | Edit::AddOcrText { .. } => Scope::Content,
        Edit::Batch { edits, .. } => {
            let mut scopes = edits.iter().map(scope_of);
            let first = scopes.next().unwrap_or(Scope::Full);
            if scopes.all(|s| s == first) { first } else { Scope::Full }
        }
        _ => Scope::Full,
    }
}

/// One undo/redo step: its label, the document state, its passwords, and what it changed.
pub(crate) type Snapshot = (Label, craft_pdf::cos::Document, Keys, Scope);

/// Editing state of a document (absent when the document cannot be edited yet, e.g. encrypted).
#[derive(Clone)]
pub(crate) struct Editor {
    pub(crate) cos: craft_pdf::cos::Document,
    /// The file as last opened or saved. Incremental saves append to it, and Revert opens it.
    /// Undo may restore a snapshot whose own base is an earlier revision; this does not follow it.
    pub(crate) saved: Arc<Vec<u8>>,
    /// The on-disk prefix excludes any layout or repair revision appended on open.
    pub(crate) file_size: usize,
    /// Passwords that open [`Self::saved`].
    pub(crate) saved_keys: Keys,
    /// [`Self::saved`] was never written where the document belongs: a new document (combine,
    /// extract, create) or one restored from recovery. It stays unsaved until a save, whatever
    /// undo brings back, or closing it would lose the whole document without asking.
    pub(crate) unsaved_file: bool,
    pub(crate) undo: Vec<Snapshot>,
    pub(crate) redo: Vec<Snapshot>,
    pub(crate) keys: Keys,
    /// Display appearances built for annotations without any, reused while no annotation edit
    /// runs (content edits leave every annotation dictionary alone). Cleared on any refresh
    /// that may change annotations; see [`AppearanceCache`].
    pub(crate) appearances: AppearanceCache,
    /// Display appearances drawn for form fields the file leaves to the viewer (#3470), reused
    /// for each widget while the objects it was drawn from are unchanged; see
    /// [`skaf_forms::FieldAppearanceCache`].
    pub(crate) field_appearances: skaf_forms::FieldAppearanceCache,
    /// The text blocks last computed for one page, reused while the document is unchanged.
    pub(crate) text_blocks: TextBlocksCache,
    /// A signed file that opening appended revisions to (an XFA form's layout, the values from
    /// its data, its open scripts): the file as it was read, which the signatures are validated
    /// against until the user changes something or saves (#2759).
    pub(crate) as_opened: Option<AsOpened>,
}

/// The file as read, before opening appended Skaf's own revisions to it.
#[derive(Clone)]
pub(crate) struct AsOpened {
    pub(crate) cos: craft_pdf::cos::Document,
    pub(crate) bytes: Arc<Vec<u8>>,
}

/// One page's text blocks ([`skaf_edit::text_blocks`]) and the document state they were read
/// from. Opening a paragraph and applying its edit both need them, and grouping a long page is not
/// cheap. The state ([`craft_pdf::cos::ReadState`]) changes with every edit and save and returns
/// with undo, so a stale entry never matches, also after the document has been edited.
#[derive(Default)]
pub(crate) struct TextBlocksCache(std::sync::Mutex<Option<CachedTextBlocks>>);

/// The document state, the page (0-based) and its text blocks.
type CachedTextBlocks = (craft_pdf::cos::ReadState, usize, Arc<Vec<skaf_edit::TextBlock>>);

impl Clone for TextBlocksCache {
    fn clone(&self) -> Self {
        // A poisoned cache only loses the cached blocks.
        Self(std::sync::Mutex::new(self.0.lock().ok().and_then(|c| c.clone())))
    }
}

impl Editor {
    /// Limit the distinct *old* byte buffers retained by history after a save.
    /// Keep the nearest contiguous undo steps first, then redo. Multiple edits
    /// to the same revision share one allocation, charged once by Arc identity.
    pub(crate) fn trim_saved_revisions(&mut self, mut remaining: usize) {
        let mut seen = std::collections::HashSet::new();
        seen.insert(Arc::as_ptr(&self.saved));
        for stack in [&mut self.undo, &mut self.redo] {
            let mut keep = 0;
            for (_, graph, _, _) in stack.iter().rev() {
                let bytes = graph.bytes();
                let key = Arc::as_ptr(bytes);
                if !seen.contains(&key) {
                    let Some(left) = remaining.checked_sub(bytes.capacity()) else { break };
                    remaining = left;
                    seen.insert(key);
                }
                keep += 1;
            }
            stack.drain(..stack.len() - keep);
        }
    }

    /// The text blocks on `page` (0-based), from the cache when the document hasn't changed.
    pub(crate) fn text_blocks(&self, page: usize) -> Result<Arc<Vec<skaf_edit::TextBlock>>, EditError> {
        if let Ok(cache) = self.text_blocks.0.lock()
            && let Some((state, p, blocks)) = cache.as_ref()
            && *p == page
            && state.matches(&self.cos)
        {
            return Ok(blocks.clone());
        }
        let blocks = Arc::new(skaf_edit::text_blocks(&self.cos, page)?);
        if let Ok(mut cache) = self.text_blocks.0.lock() {
            *cache = Some((self.cos.read_state(), page, blocks.clone()));
        }
        Ok(blocks)
    }
}

/// What an edit is called in the Edit menu and in the history ("Undo Rotate pages"), in two parts:
/// a whole English wording, and the one value the document itself supplies for the wording's hole
/// (a file name, a field name). An interface in another language looks the wording up and says the
/// label with [`said`](Self::said); [`as_str`](Self::as_str) is the English, said the same way, so
/// the two cannot drift apart.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    /// The wording, with one named hole (`{name}`) where `value` goes. Listed in [`EDIT_LABELS`](crate::EDIT_LABELS).
    pub wording: &'static str,
    /// What the document supplies, when the wording has a hole for it.
    pub value: Option<String>,
    text: String,
}

impl Label {
    /// A wording with nothing to fill in.
    pub fn of(wording: &'static str) -> Self {
        Self { wording, value: None, text: wording.to_string() }
    }

    /// A wording whose hole the document fills in.
    pub fn with(wording: &'static str, value: impl Into<String>) -> Self {
        let mut label = Self { wording, value: Some(value.into()), text: String::new() };
        label.text = label.said(wording);
        label
    }

    /// The label read with this wording: the interface's translation of [`wording`](Self::wording),
    /// or the English wording itself. What the document supplies goes in as it stands and is not
    /// read again, so a name with braces in it stays whole.
    pub fn said(&self, wording: &str) -> String {
        let Some(value) = &self.value else { return wording.to_owned() };
        // `{` and `}` are ASCII, so these are char boundaries.
        match (wording.find('{'), wording.find('}')) {
            (Some(open), Some(close)) if open < close => {
                let mut said = String::with_capacity(wording.len() + value.len());
                said.push_str(&wording[..open]);
                said.push_str(value);
                said.push_str(&wording[close + 1..]);
                said
            }
            // A translation that lost its hole is said as it stands rather than losing the value.
            _ => wording.to_owned(),
        }
    }

    /// The label as English reads it.
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl std::fmt::Display for Label {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// The passwords after `edit`, if it changes them.
pub(crate) fn keys_after(edit: &Edit) -> Option<Keys> {
    match edit {
        Edit::Protect(p) => {
            Some(Keys { render: p.open_password.clone(), reopen: p.permissions_password.clone().or_else(|| p.open_password.clone()) })
        }
        Edit::RemoveProtection => Some(Keys::default()),
        Edit::Batch { edits, .. } => edits.iter().rev().find_map(keys_after),
        _ => None,
    }
}

#[cfg(test)]
mod budget_tests {
    use crate::{Edit, Session, panic_on_refresh};

    fn rotate() -> Edit {
        Edit::RotatePages { pages: vec![0], degrees: 90 }
    }

    #[test]
    fn a_failed_refresh_keeps_the_redo_branch() {
        let mut session = Session::new();
        let id = session.open_new("example", session.create_blank(100., 200., 1).unwrap()).unwrap();
        session.apply(id, rotate()).unwrap();
        session.undo(id).unwrap();
        panic_on_refresh(1);
        assert!(session.apply(id, rotate()).is_err());
        session.redo(id).unwrap();
        assert_eq!(session.get(id).unwrap().info.pages[0].rotation, 90);
    }

    #[test]
    fn budget_counts_shared_bases_once_and_retains_a_contiguous_history() {
        let mut session = Session::new();
        let id = session.open_new("example", session.create_blank(100., 200., 1).unwrap()).unwrap();
        session.apply(id, rotate()).unwrap();
        let first = session.save_bytes(id).unwrap();
        let budget = first.capacity();
        session.mark_saved(id, first, None).unwrap();
        for _ in 0..3 {
            session.apply(id, rotate()).unwrap();
        }
        let next = session.save_bytes(id).unwrap();
        session.mark_saved(id, next, None).unwrap();
        let editor = session.doc_mut(id).unwrap().editor.as_mut().unwrap();
        editor.trim_saved_revisions(budget);
        assert_eq!(editor.undo.len(), 3);
        for _ in 0..3 {
            session.undo(id).unwrap();
        }
        assert!(session.undo(id).is_err());
        assert_eq!(session.get(id).unwrap().info.pages[0].rotation, 90);
        session.redo(id).unwrap();
    }
}
