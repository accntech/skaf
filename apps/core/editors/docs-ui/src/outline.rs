//! Remember expanded headings across edits and refresh page numbers after reflow.
use skaf_docs::{
    Session,
    doc::{Pos, StoryRef},
    layout::DocLayout,
};
use std::sync::{Arc, Weak};

pub struct Heading {
    pub pos: Pos,
    pub level: u8,
    pub title: String,
    pub page: usize,
    pub folded: bool,
}

#[derive(Default)]
pub struct Outline {
    revision: u64,
    layout: Weak<DocLayout>,
    rows: Vec<Heading>,
}

impl Outline {
    pub fn headings(&mut self, session: &Session, layout: &Arc<DocLayout>) -> &[Heading] {
        if self.revision == session.rev() && self.layout.ptr_eq(&Arc::downgrade(layout)) {
            return &self.rows;
        }
        let doc = &session.doc;
        let folded = self
            .rows
            .iter()
            .filter(|h| h.folded)
            .map(|h| (&h.pos, h.title.as_str()))
            .collect::<std::collections::HashSet<_>>();
        let headings = doc
            .para_paths(StoryRef::Body)
            .into_iter()
            .filter_map(|path| {
                let pos = Pos::new(StoryRef::Body, path, 0);
                let p = doc.para_at(&pos)?;
                let level = doc.styles.resolve_para(&p.props).outline_level?;
                let title = p.plain_text().trim().to_owned();
                let page = layout.caret_on(&pos, 0)?.page;
                (!title.is_empty()).then_some(Heading {
                    folded: folded.contains(&(&pos, title.as_str())),
                    pos,
                    level,
                    title,
                    page,
                })
            })
            .collect();
        self.revision = session.rev();
        self.layout = Arc::downgrade(layout);
        self.rows = headings;
        &self.rows
    }

    pub fn fold_all(&mut self, collapse: bool) {
        for i in 0..self.rows.len() {
            self.rows[i].folded = collapse
                && self
                    .rows
                    .get(i + 1)
                    .is_some_and(|next| next.level > self.rows[i].level);
        }
    }

    pub fn toggle(&mut self, revision: u64, index: usize) -> bool {
        if self.revision == revision
            && let Some(heading) = self.rows.get_mut(index)
        {
            heading.folded = !heading.folded;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflow_refreshes_headings_and_keeps_folded_branches() {
        let mut doc = skaf_docs::doc::Document::from_text("One\nTwo\nThree");
        for (index, level) in [0, 1, 0].into_iter().enumerate() {
            doc.para_mut(StoryRef::Body, &Pos::body(index, 0).path)
                .unwrap()
                .props
                .outline_level = Some(level);
        }
        let mut session = Session::new(doc);
        let mut outline = Outline::default();
        let unpaginated = Arc::new(DocLayout::default());
        assert!(outline.headings(&session, &unpaginated).is_empty());
        let layout = session.layout();
        assert_eq!(outline.headings(&session, &layout).len(), 3);
        outline.fold_all(true);
        let reflow = Arc::new((*layout).clone());
        let rows = outline.headings(&session, &reflow);
        assert!(rows[0].folded);
        assert!(!rows[1].folded && !rows[2].folded);
        assert!(!outline.toggle(session.rev().wrapping_add(1), 0));
        assert!(outline.toggle(session.rev(), 0));
        assert!(!outline.headings(&session, &reflow)[0].folded);
    }
}
