use super::{BTreeSet, BoxRoutes, Document, HashSet, InlineObject, PartKind, StoryQueue, StoryRef, box_edge, section};
use crate::{
    numbering,
    text_walk::{notes_and_boxes, story_word_count_of},
};

impl Document {
    pub fn word_count(&self) -> usize {
        self.story_word_count(StoryRef::Body)
    }

    pub fn word_count_including_notes(&self) -> usize {
        let mut total = 0usize;
        for story in self.counted_stories() {
            total = total.saturating_add(self.story_word_count(story));
        }
        total
    }

    pub fn story_word_count(&self, story: StoryRef) -> usize {
        self.story(story).map_or(0, |blocks| story_word_count_of(blocks, &self.numbering, &self.styles, &mut numbering::Counters::default(), 0))
    }

    pub fn counted_stories(&self) -> Vec<StoryRef> {
        let mut walks = StoryQueue::default();
        walks.push(StoryRef::Body);
        self.follow_stories(&mut walks, false, notes_and_boxes);
        walks.order
    }

    pub fn shown_stories(&self) -> Vec<StoryRef> {
        self.shown_stories_with_text_boxes(InlineObject::text_boxes)
    }

    /// Visit the body and its dependencies, then the displayed running headers and footers.
    pub fn shown_stories_with_text_boxes(&self, mut text_boxes: impl FnMut(&InlineObject) -> Vec<u32>) -> Vec<StoryRef> {
        let linked_followers: HashSet<_> = {
            let routes = BoxRoutes::index(self);
            routes.starts(self).flat_map(|first| routes.walk(first).skip(1)).collect()
        };
        let mut edges = |object: &InlineObject| {
            if matches!(object, InlineObject::NoteRef { .. }) {
                return notes_and_boxes(object);
            }
            text_boxes(object).into_iter().filter(|id| !linked_followers.contains(id)).map(box_edge).collect()
        };
        let mut walks = StoryQueue::default();
        walks.push(StoryRef::Body);
        self.follow_stories(&mut walks, false, &mut edges);

        let mut page_stories = self.running_page_stories();
        // The caller can supply a callback with state. Scan each running story
        // once in this phase, even if the body phase reached it already.
        self.follow_stories(&mut page_stories, false, edges);
        for story in page_stories.order {
            walks.push(story);
        }
        walks.order
    }

    fn running_page_stories(&self) -> StoryQueue {
        let mut running = [section::HeaderSet::default(); 2];
        let mut page_stories = StoryQueue::default();
        for (_, section) in self.section_ends() {
            let overrides = [section.headers, section.footers];
            for (prev, own) in running.iter_mut().zip(overrides) {
                prev.default = own.default.or(prev.default);
                prev.first = own.first.or(prev.first);
                prev.even = own.even.or(prev.even);
                let even = prev.even.filter(|_| self.settings.even_odd_headers);
                let slots = if section.title_page { [prev.first, even, prev.default] } else { [prev.default, even, None] };
                for id in slots.into_iter().flatten() {
                    if matches!(self.parts.get(&id).map(|part| part.kind), Some(PartKind::Header | PartKind::Footer)) {
                        page_stories.push(StoryRef::part(id));
                    }
                }
            }
        }
        page_stories
    }

    pub fn shown_text_boxes(&self) -> BTreeSet<u32> {
        self.shown_text_boxes_in(false)
    }

    pub fn accepted_text_boxes(&self) -> BTreeSet<u32> {
        self.shown_text_boxes_in(true)
    }
}
