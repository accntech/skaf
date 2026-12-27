use std::{collections::HashMap, ops::Range};

use document::{Document, InlineObject, Path, Pos, StoryRef, para::OBJ};

/// The union of the text ranges covered by comments, indexed by story.
#[derive(Debug, Default)]
pub struct CommentRanges(HashMap<StoryRef, Vec<Range<Pos>>>);

impl CommentRanges {
    pub(crate) fn new(doc: &Document) -> Self {
        let mut stories = HashMap::new();
        for story in std::iter::once(StoryRef::Body).chain(doc.parts.keys().copied().map(StoryRef::part)) {
            let mut starts = HashMap::new();
            let mut ranges: Vec<Range<Pos>> = Vec::new();
            doc.visit_paragraphs(story, |route, paragraph| {
                if paragraph.objects.is_empty() {
                    return;
                }
                for (offset, object) in paragraph.objects_with_offsets() {
                    match *object {
                        InlineObject::CommentStart { id } if doc.comments.contains_key(&id) => {
                            starts.entry(id).or_insert_with(|| Pos::new(story, Path(route.to_vec()), offset + OBJ.len_utf8()));
                        }
                        InlineObject::CommentEnd { id } => {
                            // An end without a matching start is a point comment.
                            if let Some(start) = starts.remove(&id) {
                                let end = Pos::new(story, Path(route.to_vec()), offset);
                                if start < end {
                                    ranges.push(start..end);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            });
            ranges.sort_unstable_by(|a, b| a.start.cmp(&b.start));
            let mut merged: Vec<Range<Pos>> = Vec::new();
            for range in ranges {
                if let Some(last) = merged.last_mut().filter(|last| range.start <= last.end) {
                    if last.end < range.end {
                        last.end = range.end;
                    }
                } else {
                    merged.push(range);
                }
            }
            if !merged.is_empty() {
                stories.insert(story, merged);
            }
        }
        Self(stories)
    }

    pub(crate) fn in_story(&self, story: StoryRef) -> &[Range<Pos>] {
        self.0.get(&story).map_or(&[], Vec::as_slice)
    }
}
