//! Word's Reviewing Pane only lists a reply with a document reference, even
//! when commentsExtended.xml already links its paragraph to the parent.
use anyhow::{Result, ensure};
use skaf_docs_engine::doc::{Document, InlineObject, Pos, StoryRef, para::OBJ};
use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Default)]
struct Anchor {
    start: Option<Pos>,
    end: Option<Pos>,
}

pub(super) fn for_write(doc: &Document) -> Result<Cow<'_, Document>> {
    let mut children = BTreeMap::<u32, Vec<u32>>::new();
    for (&id, comment) in &doc.comments {
        if let Some(parent) = comment.parent {
            children.entry(parent).or_default().push(id);
        }
    }
    if children.is_empty() {
        return Ok(Cow::Borrowed(doc));
    }

    // Keep imported anchors intact. Walk all stories, including table cells,
    // so that a response can share a range spanning multiple paragraphs.
    let mut anchors = BTreeMap::<u32, Anchor>::new();
    let stories =
        std::iter::once(StoryRef::Body).chain(doc.parts.keys().copied().map(StoryRef::part));
    for story in stories {
        for path in doc.para_paths(story) {
            let Some(p) = doc.para(story, &path) else {
                continue;
            };
            for off in p.object_offsets() {
                let pos = || Pos::new(story, path.clone(), off);
                match p.object_at(off) {
                    Some(InlineObject::CommentStart { id }) => {
                        anchors.entry(*id).or_default().start = Some(pos())
                    }
                    Some(InlineObject::CommentEnd { id }) => {
                        anchors.entry(*id).or_default().end = Some(pos())
                    }
                    _ => {}
                }
            }
        }
    }

    // Skaf Docs adds only the parent link for a new reply. Propagate the
    // nearest existing range once per descendant, even for nested replies.
    let mut queue: VecDeque<_> = anchors.keys().copied().collect();
    let mut insertions = Vec::new();
    while let Some(parent) = queue.pop_front() {
        let Some(ids) = children.remove(&parent) else {
            continue;
        };
        let anchor = anchors[&parent].clone();
        for id in ids {
            if anchors.contains_key(&id) {
                continue;
            }
            if let Some(mut start) = anchor.start.clone() {
                start.off += OBJ.len_utf8();
                insertions.push((start, InlineObject::CommentStart { id }));
            }
            // Word reads the reference emitted at the end marker in
            // document order. The parent must precede its replies.
            let mut end = anchor
                .end
                .clone()
                .or_else(|| anchor.start.clone())
                .ok_or_else(|| anyhow::anyhow!("Missing comment anchor."))?;
            end.off += OBJ.len_utf8();
            insertions.push((end, InlineObject::CommentEnd { id }));
            anchors.insert(id, anchor.clone());
            queue.push_back(id);
        }
    }
    ensure!(
        children.is_empty(),
        "A reply has no anchored parent. The document was not saved."
    );

    // Preserve the live selection and undo history. Insert from right to
    // left so earlier offsets remain valid, including collapsed ranges.
    let mut output = Cow::Borrowed(doc);
    insertions.sort_by(|a, b| a.0.cmp(&b.0));
    for (pos, obj) in insertions.into_iter().rev() {
        output
            .to_mut()
            .insert_object(&pos, obj, &Default::default())?;
    }
    Ok(output)
}
