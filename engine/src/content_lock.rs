//! Baya PDF page-content locks follow the object in user space as inventory indexes change.
use baya_pdf_model::page_at;
use craft_pdf::cos::{Document as Cos, ObjRef, Object};

use crate::{ComponentTarget, Document, Edit, EditError, ObjectKind, ObjectTarget};

const KEY: &[u8] = b"BayaPDFContentLocks";
type Rect = [f64; 4];

/// An existing page object, indexed by the same inventory as its editing tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentTarget {
    Text(usize),
    Image(usize),
    Vector(usize),
}

impl ContentTarget {
    fn kind(self) -> i64 {
        match self {
            Self::Text(_) => 0,
            Self::Image(_) => 1,
            Self::Vector(_) => 2,
        }
    }

    fn rect(self, doc: &Cos, page: usize) -> Result<Rect, EditError> {
        let rect = match self {
            Self::Text(index) => baya_pdf_edit::text_blocks(doc, page)?.get(index).map(|b| b.rect),
            Self::Image(index) => baya_pdf_edit::page_images(doc, page)?.get(index).map(|i| i.rect),
            Self::Vector(index) => crate::artwork::vector_artwork(doc, page)?.into_iter().find(|v| v.index == index).map(|v| v.rect),
        };
        rect.filter(|r| r.iter().all(|n| n.is_finite() && n.abs() <= 1e9))
            .ok_or_else(|| EditError::Invalid("This page object is no longer available.".into()))
    }
}

/// Store geometry, in thousandths of a point, in the page dictionary. No text or image
/// bytes are copied. An exact overlap of same-kind objects shares a lock.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Entry {
    kind: i64,
    rect: [i64; 4],
}

impl Entry {
    fn new(kind: i64, rect: Rect) -> Self {
        Self { kind, rect: rect.map(|n| (n * 1_000.).round() as i64) }
    }

    fn read(obj: &Object) -> Option<Self> {
        let [kind, l, b, r, t] = obj.as_array()?.as_slice() else { return None };
        Some(Self { kind: kind.as_int()?, rect: [l.as_int()?, b.as_int()?, r.as_int()?, t.as_int()?] })
    }

    fn object(self) -> Object {
        let [l, b, r, t] = self.rect;
        Object::Array([self.kind, l, b, r, t].map(Object::Int).to_vec())
    }
}

fn page_locks(doc: &Cos, page: usize) -> Option<(ObjRef, Vec<Entry>)> {
    let p = page_at(doc, page)?;
    let locks = p.dict.get(KEY).map(|o| doc.resolve(o));
    let locks = locks.as_ref().and_then(|o| o.as_array()).map_or_else(Vec::new, |o| o.iter().filter_map(Entry::read).collect());
    Some((p.obj, locks))
}

fn locked(doc: &Cos, page: usize, target: ContentTarget) -> Result<bool, EditError> {
    let Some((_, locks)) = page_locks(doc, page) else { return Ok(false) };
    if !locks.iter().any(|entry| entry.kind == target.kind()) {
        return Ok(false);
    }
    Ok(locks.contains(&Entry::new(target.kind(), target.rect(doc, page)?)))
}

impl Document {
    /// Whether the selected page object has a Baya PDF edit lock.
    pub fn content_locked(&self, page: usize, target: ContentTarget) -> bool {
        self.editor.as_ref().is_some_and(|editor| locked(&editor.cos, page, target).unwrap_or(false))
    }
}

pub(crate) fn set(doc: &mut Cos, page: usize, target: ContentTarget, lock: bool) -> Result<(), EditError> {
    let (reference, mut entries) = page_locks(doc, page).ok_or(baya_pdf_edit::EditError::NoSuchPage(page))?;
    let entry = Entry::new(target.kind(), target.rect(doc, page)?);
    if entries.contains(&entry) == lock {
        return Ok(());
    }
    if lock {
        entries.push(entry);
    } else {
        entries.retain(|e| *e != entry);
    }
    doc.update_dict(reference, |d| {
        if entries.is_empty() {
            d.remove(KEY);
        } else {
            d.set(KEY.to_vec(), Object::Array(entries.into_iter().map(Entry::object).collect()));
        }
    })
    .map_err(baya_pdf_edit::EditError::from)?;
    Ok(())
}

fn refuse() -> EditError {
    EditError::Invalid("Unlock the page object before editing it.".into())
}

pub(crate) fn check(doc: &Cos, edit: &Edit) -> Result<(), EditError> {
    let (page, target) = match edit {
        Edit::FramedText(edit) => return check(doc, &edit.edit),
        Edit::EditTextBlock { page, block, .. } => (*page, ContentTarget::Text(*block)),
        Edit::EditPageImage { page, index, .. } => (*page, ContentTarget::Image(*index)),
        Edit::MoveVectorArtwork { page, index, .. } | Edit::DeleteVectorArtwork { page, index } => (*page, ContentTarget::Vector(*index)),
        Edit::EditTextLine { page, line, .. } => {
            let Some((_, entries)) = page_locks(doc, *page) else { return Ok(()) };
            if !entries.iter().any(|entry| entry.kind == 0) {
                return Ok(());
            }
            let matches = baya_pdf_edit::text_blocks(doc, *page)?.iter().any(|b| b.lines.contains(line) && entries.contains(&Entry::new(0, b.rect)));
            return if matches { Err(refuse()) } else { Ok(()) };
        }
        Edit::MoveObjects { page, objects, .. } | Edit::DeleteObjects { page, objects } => return check_objects(doc, *page, objects),
        Edit::MoveComponents { page, targets, .. } => {
            for target in targets {
                let target = match *target {
                    ComponentTarget::Text(index) => ContentTarget::Text(index),
                    ComponentTarget::Image(index) => ContentTarget::Image(index),
                    ComponentTarget::Vector(index) => ContentTarget::Vector(index),
                    ComponentTarget::Annotation(_) => continue,
                };
                if locked(doc, *page, target)? {
                    return Err(refuse());
                }
            }
            return Ok(());
        }
        Edit::SetQrCode { page, index: Some(index), .. }
        | Edit::UpdateContent { page, index, .. }
        | Edit::DeleteContent { page, index }
        | Edit::ReplaceImage { page, index, .. } => {
            return check_objects(doc, *page, &[ObjectTarget { kind: ObjectKind::Added, index: *index }]);
        }
        _ => return Ok(()),
    };
    if locked(doc, page, target)? { Err(refuse()) } else { Ok(()) }
}

// Mixed-object inventory uses a cropped image rectangle and the full text box for
// Baya PDF-added paragraphs. Those may contain or be contained by the lock bounds.
fn check_objects(doc: &Cos, page: usize, targets: &[ObjectTarget]) -> Result<(), EditError> {
    let Some((_, entries)) = page_locks(doc, page) else { return Ok(()) };
    if entries.is_empty() {
        return Ok(());
    }
    let inventory = baya_pdf_edit::editable_objects(doc, page)?;
    let contains = |outer: [i64; 4], inner: [i64; 4]| outer[0] <= inner[0] && outer[1] <= inner[1] && outer[2] >= inner[2] && outer[3] >= inner[3];
    for item in inventory.into_iter().filter(|item| targets.contains(&item.target)) {
        let kind = match item.target.kind {
            ObjectKind::Text => 0,
            ObjectKind::Image => 1,
            ObjectKind::Added if item.content_type == "text" => 0,
            ObjectKind::Added => 1,
        };
        let item_rect = Entry::new(kind, item.rect).rect;
        if entries.iter().any(|entry| {
            entry.kind == kind
                && (entry.rect == item_rect
                    || item.target.kind != ObjectKind::Text && (contains(entry.rect, item_rect) || contains(item_rect, entry.rect)))
        }) {
            return Err(refuse());
        }
    }
    Ok(())
}

pub(crate) fn text_lock_test(doc: &Cos, page: usize) -> impl Fn(Rect) -> bool + use<> {
    let entries = page_locks(doc, page).map_or_else(Vec::new, |(_, entries)| entries);
    move |rect| entries.contains(&Entry::new(0, rect))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ImageEdit, Session};
    use baya_pdf_testkit::Pdf;
    use std::sync::Arc;

    #[test]
    fn page_locks_use_the_baya_pdf_key() {
        let mut doc = Cos::open(Arc::new(crate::tests::fixture(1))).unwrap();
        let target = ContentTarget::Text(0);
        set(&mut doc, 0, target, true).unwrap();
        assert!(page_at(&doc, 0).unwrap().dict.contains(b"BayaPDFContentLocks"));
        set(&mut doc, 0, target, false).unwrap();
        assert!(!page_at(&doc, 0).unwrap().dict.contains(b"BayaPDFContentLocks"));
    }

    #[test]
    fn content_locks_survive_index_changes_save_and_undo() {
        let bytes = Pdf::new()
            .objs([
                "<< /Type /Catalog /Pages 2 0 R >>",
                "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 400] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> /XObject << /Art 6 0 R >> >> >>",
            ])
            .stream("", "BT /F1 12 Tf 30 350 Td (First paragraph) Tj ET BT /F1 12 Tf 30 260 Td (Protected paragraph) Tj ET 35 140 50 20 re f q 1 0 0 1 110 90 cm /Art Do Q")
            .obj("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>")
            .stream("/Type /XObject /Subtype /Form /BBox [0 0 50 30] /Resources << >>", "0 0.8 0 rg 0 0 50 30 re f")
            .build();
        let mut session = Session::new();
        let id = session.open("objects.pdf", None, Arc::new(bytes), None).unwrap();
        let locked = |session: &Session, index| session.get(id).unwrap().content_locked(0, index);
        let vector = session.get(id).unwrap().canvas_vectors_job(0).unwrap()()[0].index;
        let apply_lock = |session: &mut Session, target, locked| {
            session.apply(id, Edit::LockContent { page: 0, target, locked }).unwrap();
        };
        let edit_text = |block| Edit::EditTextBlock { page: 0, block, text: "Updated paragraph".into(), style: Default::default() };
        let edit_image = Edit::EditPageImage { page: 0, index: 0, change: ImageEdit::Move([100., 40., 150., 70.]) };
        let edit_vector = Edit::MoveVectorArtwork { page: 0, index: vector, rect: [50., 100., 100., 120.] };
        for (index, edit) in [
            (ContentTarget::Text(1), edit_text(1)),
            (ContentTarget::Image(0), edit_image.clone()),
            (ContentTarget::Vector(vector), edit_vector.clone()),
        ] {
            assert!(!locked(&session, index));
            apply_lock(&mut session, index, true);
            assert!(locked(&session, index));
            assert!(session.apply(id, edit).unwrap_err().to_string().contains("Unlock"));
        }
        session.undo(id).unwrap();
        assert!(!locked(&session, ContentTarget::Vector(vector)));
        session.redo(id).unwrap();
        assert!(locked(&session, ContentTarget::Vector(vector)));
        assert!(!locked(&session, ContentTarget::Text(0)));
        let replacement = session
            .get(id)
            .unwrap()
            .plan_replace(
                &[0],
                &crate::find_replace::Replace { find: "paragraph".into(), with: "section".into(), ..Default::default() },
                crate::find_replace::Which::All,
                None,
            )
            .unwrap();
        assert_eq!(replacement.replaced, 1);
        session.apply(id, replacement.edit.unwrap()).unwrap();
        let blocks = session.get(id).unwrap().text_blocks(0);
        let first = blocks.iter().position(|b| b.text.contains("First section")).unwrap();
        session.apply(id, Edit::EditTextBlock { page: 0, block: first, text: String::new(), style: Default::default() }).unwrap();
        let blocks = session.get(id).unwrap().text_blocks(0);
        let protected = blocks.iter().position(|b| b.text.contains("Protected paragraph")).unwrap();
        assert_eq!(protected, 0);
        assert!(locked(&session, ContentTarget::Text(protected)));
        let bytes = session.save_bytes(id).unwrap();
        let mut reopened = Session::new();
        let reopened_id = reopened.open("reopened.pdf", None, bytes, None).unwrap();
        for (target, edit) in [
            (ContentTarget::Text(protected), edit_text(protected)),
            (ContentTarget::Image(0), edit_image),
            (ContentTarget::Vector(vector), edit_vector),
        ] {
            assert!(reopened.get(reopened_id).unwrap().content_locked(0, target));
            reopened.apply(reopened_id, Edit::LockContent { page: 0, target, locked: false }).unwrap();
            assert!(!reopened.get(reopened_id).unwrap().content_locked(0, target));
            reopened.apply(reopened_id, edit).unwrap();
        }
    }
}
