use anyhow::{Context as _, Result, ensure};
use skaf_pdf_engine::{DocId, Document, Edit, render::Annotation};

pub(super) type Key = (usize, usize);

/// A popup may outlive the revision whose annotation indices it displays.
#[derive(Clone, Copy)]
pub struct CommentTarget {
    pub(super) doc: DocId,
    pub(super) generation: u64,
    pub(super) key: Key,
    pub(super) locked: bool,
}

impl CommentTarget {
    pub(super) fn for_row(doc: &Document, a: &Annotation) -> Self {
        Self {
            doc: doc.id,
            generation: doc.edit_generation(),
            key: key(a),
            locked: a.locked,
        }
    }

    // Page content and annotation formatting can change without reordering annotations.
    pub(crate) fn follow_page_edit(&mut self, before: (DocId, u64), doc: &Document) {
        if (self.doc, self.generation) == before && self.doc == doc.id {
            self.generation = doc.edit_generation();
        }
    }

    pub(super) fn resolve(self, doc: &Document) -> Result<&Annotation> {
        ensure!(
            self.doc == doc.id && self.generation == doc.edit_generation(),
            "The document changed. Select the comment again."
        );
        doc.info
            .annotations
            .iter()
            .find(|a| key(a) == self.key && visible(a))
            .context("This comment is unavailable.")
    }
}

pub(super) fn key(a: &Annotation) -> Key {
    (a.page, a.index)
}

pub(super) fn visible(a: &Annotation) -> bool {
    a.state.is_none()
        && !a.is_group_member()
        && !matches!(a.subtype.as_str(), "Link" | "Popup" | "Widget")
}

impl CommentTarget {
    pub(super) fn lock_edit(self, doc: &Document) -> Result<Option<(Edit, bool)>> {
        ensure!(
            doc.allows_annotation(),
            "This PDF does not permit annotation changes."
        );
        let annotation = self.resolve(doc)?;
        let (page, index) = self.key;
        Ok((annotation.locked == self.locked).then(|| {
            (
                Edit::LockAnnotation {
                    page,
                    index,
                    locked: !self.locked,
                },
                annotation.is_comment(),
            )
        }))
    }

    pub(super) fn delete_edit(self, doc: &Document) -> Result<Edit> {
        let annotation = self.resolve(doc)?;
        ensure!(!annotation.locked, "This comment is locked.");
        let (page, index) = self.key;
        Ok(Edit::DeleteAnnotation { page, index })
    }
}

pub(super) fn contents_edit(
    doc: &Document,
    page: usize,
    index: usize,
    text: String,
) -> Result<Option<Edit>> {
    let annotation = doc
        .info
        .annotations
        .iter()
        .find(|a| key(a) == (page, index))
        .context("This comment is unavailable.")?;
    Ok(
        (annotation.contents.as_deref() != Some(&text)).then_some(Edit::SetAnnotationContents {
            page,
            index,
            text,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use skaf_pdf_engine::{NewAnnotation, Session, Shape, Style};

    #[test]
    fn comment_text_is_preserved_and_stale_targets_are_rejected() {
        let mut session = Session::new();
        let bytes = session.create_blank(200., 200., 1).unwrap();
        let id = session.open_new("Comments.pdf", bytes).unwrap();
        let shape = Shape::Note {
            at: [50., 100.],
            icon: Default::default(),
        };
        session
            .apply(
                id,
                Edit::AddAnnotation(NewAnnotation {
                    page: 0,
                    style: Style::default_for(&shape),
                    shape,
                    author: String::new(),
                    contents: "first".into(),
                }),
            )
            .unwrap();
        let doc = session.get(id).unwrap();
        let target = CommentTarget::for_row(doc, &doc.info.annotations[0]);
        let (page, index) = target.key;
        assert!(
            contents_edit(doc, page, index, "first".into())
                .unwrap()
                .is_none()
        );
        let message = "  updated\nmessage  ";
        let edit = contents_edit(doc, page, index, message.into())
            .unwrap()
            .unwrap();
        assert!(matches!(&edit, Edit::SetAnnotationContents { text, .. } if text == message));
        session.apply(id, edit).unwrap();
        let doc = session.get(id).unwrap();
        assert_eq!(
            doc.info.annotations[0].contents.as_deref(),
            Some("updated\nmessage")
        );
        assert!(target.lock_edit(doc).is_err());
        assert!(target.delete_edit(doc).is_err());

        let mut current = target;
        current.follow_page_edit((id, doc.edit_generation()), doc);
        assert!(current.resolve(doc).is_err());
        current.follow_page_edit((id, target.generation), doc);
        assert!(matches!(
            current.delete_edit(doc).unwrap(),
            Edit::DeleteAnnotation { page: 0, index: 0 }
        ));
        let mut hidden = doc.info.annotations[0].clone();
        for subtype in ["Widget", "Link", "Popup"] {
            hidden.subtype = subtype.into();
            assert!(!visible(&hidden));
        }
        let (lock, _) = current.lock_edit(doc).unwrap().unwrap();
        session.apply(id, lock).unwrap();
        let doc = session.get(id).unwrap();
        // Only the command captured at the revision just edited can follow it.
        let before = (id, current.generation);
        for (mut command, follows) in [
            (crate::Command::EditComment(current), true),
            (crate::Command::SetCommentLock(current), true),
            (crate::Command::EditComment(target), false),
            (crate::Command::SetCommentLock(target), false),
        ] {
            command.follow_page_edit(before, doc);
            let (crate::Command::EditComment(row) | crate::Command::SetCommentLock(row)) = command
            else {
                panic!("Expected a comment command")
            };
            if follows {
                assert_eq!(key(row.resolve(doc).unwrap()), (page, index));
            } else {
                assert!(row.resolve(doc).is_err());
            }
        }
        current.follow_page_edit((id, current.generation), doc);
        assert!(current.lock_edit(doc).unwrap().is_none());
        assert!(current.delete_edit(doc).is_err());
        let locked = CommentTarget::for_row(doc, &doc.info.annotations[0]);
        assert!(matches!(
            locked.lock_edit(doc).unwrap(),
            Some((Edit::LockAnnotation { locked: false, .. }, _))
        ));
    }
}
